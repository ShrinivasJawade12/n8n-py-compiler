"""Extract from File and Convert to File (n8n 2.50.11 packages/nodes-base/nodes/Files,
SpreadsheetFile/v2/fromFile.operation.ts, utils/binary.ts)."""
from __future__ import annotations

import copy
import csv
import datetime as dt
import io
import json
from typing import Any

from .. import binary as B
from .. import lodash
from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, json_stringify, to_json_value, to_str

Outputs = list[list[Item]]


def _p(ctx: NodeContext, params: dict, path: str, items: list[Item], i: int, default: Any) -> Any:
    return to_json_value(ctx.param(params, path, items[i] if items else None, i, default))


def _without(binary: dict | None, prop: str) -> dict | None:
    if binary is None:
        return None
    out = copy.deepcopy(binary)
    out.pop(prop, None)
    return out


def _keep_binary(item: Item, prop: str, keep: Any) -> dict | None:
    return item.binary if keep in ("binary", "both") else _without(item.binary, prop)


# ----------------------------------------------------------------------------- Extract from File
async def extract_from_file(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    op = _p(ctx, params, "operation", items, 0, "csv")
    if op in ("csv", "xlsx"):
        return [_spreadsheet(ctx, items, params, op, version)]
    if op in ("binaryToPropery", "fromJson", "text", "xml"):
        return [_move_to(ctx, items, params, op)]
    if op == "pdf":
        return [_pdf(ctx, items, params)]
    raise Unsupported(f"Extract from File operation '{op}'")


def _move_to(ctx: NodeContext, items: list[Item], params: dict, op: str) -> list[Item]:
    out = []
    for i, item in enumerate(items):
        opts = _p(ctx, params, "options", items, i, {}) or {}
        prop = _p(ctx, params, "binaryPropertyName", items, i, "data")
        b = B.assert_binary(item, prop)
        data = B.buffer_of(b)
        keep = opts.get("keepSource")
        new_json: dict = copy.deepcopy(item.json) if keep and keep != "binary" else {}
        if op == "binaryToPropery":
            value: Any = base64_of(data)
        else:
            enc = opts.get("encoding") or B.detect_encoding(data)
            # iconv-lite strips a BOM unless stripBOM is explicitly false.
            value = B.decode(data, enc, strip_bom=opts.get("stripBOM") is not False)
            if op == "fromJson":
                if value == "":
                    value = {}
                else:
                    try:
                        value = json.loads(value)
                    except json.JSONDecodeError:
                        raise JSError("The file selected in 'Input Binary Field' is not in JSON format") from None
        key = _p(ctx, params, "destinationKey", items, i, "data")
        lodash.set_(new_json, key, value)
        out.append(ctx.new_item(new_json, item, binary=_keep_binary(item, prop, keep)))
    return out


def base64_of(data: bytes) -> str:
    import base64

    return base64.b64encode(data).decode()


def _spreadsheet(ctx: NodeContext, items: list[Item], params: dict, op: str, version: float) -> list[Item]:
    out: list[Item] = []
    for i, item in enumerate(items):
        opts = _p(ctx, params, "options", items, i, {}) or {}
        prop = _p(ctx, params, "binaryPropertyName", items, i, "data")
        b = B.assert_binary(item, prop)
        data = B.buffer_of(b)
        header = opts.get("headerRow") is not False
        try:
            rows = _csv_rows(data, opts, header, version > 1) if op == "csv" else _xlsx_rows(data, opts, header, version >= 1.2)
        except (Unsupported, JSError):
            raise
        except Exception as e:  # noqa: BLE001 - parser errors become node errors, as in n8n
            ext = b.get("fileExtension")
            if ext and ext != op:
                raise JSError(f"The file selected in 'Input Binary Field' is not in {op} format") from e
            raise JSError(str(e)) from e
        for row in rows:
            out.append(ctx.new_item({"row": row} if not header else row, item, binary={}))
    return out


def _csv_rows(data: bytes, opts: dict, header: bool, fail_on_error: bool) -> list[Any]:
    """csv-parse with `columns` (header row) and `skip_empty_lines`, then n8n's empty-cell filter.
    Version 1 ignores parse errors and keeps the rows read before the error (n8n calls
    `parser.end()` without waiting); later versions fail."""
    text = data.decode(B.codec(opts.get("encoding") or "utf8"), errors="replace")
    if opts.get("enableBOM") and text.startswith(BOM):
        text = text[1:]
    delim = opts.get("delimiter") or ","
    if len(delim) != 1:
        raise Unsupported("a CSV delimiter of more than one character")
    records = list(csv.reader(io.StringIO(text, newline=""), delimiter=delim, strict=False))
    from_line = int(opts.get("fromLine") or 1)
    records = [r for r in records[max(from_line, 1) - 1:] if r]
    max_rows = opts.get("maxRowCount", -1)
    keep_empty = bool(opts.get("includeEmptyCells"))
    rows: list[Any] = []
    cols: list[str] | None = None
    for line, rec in enumerate(records, start=max(from_line, 1)):
        if header and cols is None:
            cols = rec
            continue
        if header:
            assert cols is not None
            if len(rec) != len(cols):
                if fail_on_error:
                    raise JSError(f"Invalid Record Length: columns length is {len(cols)}, got {len(rec)} on line {line}")
                break
            full: dict = dict(zip(cols, rec))
            row: Any = full if keep_empty else {k: v for k, v in full.items() if v != ""}
        else:
            row = rec if keep_empty else {str(j): v for j, v in enumerate(rec) if v != ""}
        rows.append(row)
        if isinstance(max_rows, (int, float)) and max_rows > -1 and len(rows) >= max_rows:
            break
    return rows


BOM = chr(0xFEFF)
_EPOCH = dt.datetime(1899, 12, 30)


def _cell(v: Any, format_dates: bool) -> Any:
    if isinstance(v, dt.datetime):
        if format_dates:
            return v.replace(tzinfo=dt.timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
        delta = v - _EPOCH
        serial = delta.days + delta.seconds / 86400 + delta.microseconds / 86400e6
        return int(serial) if serial == int(serial) else serial
    if isinstance(v, dt.date):
        return _cell(dt.datetime(v.year, v.month, v.day), format_dates)
    if isinstance(v, dt.time):
        return v.isoformat() if format_dates else (v.hour * 3600 + v.minute * 60 + v.second) / 86400
    if isinstance(v, float) and v.is_integer():
        return int(v)
    return v


def _xlsx_rows(data: bytes, opts: dict, header: bool, format_dates: bool) -> list[Any]:
    """SheetJS sheet_to_json for .xlsx, read with openpyxl."""
    from openpyxl import load_workbook

    if opts.get("range"):
        raise Unsupported("the spreadsheet 'Range' option")
    raw = bool(opts.get("rawData"))
    wb = load_workbook(io.BytesIO(data), read_only=True, data_only=True)
    if not wb.sheetnames:
        raise JSError("Spreadsheet does not have any sheets!")
    name = opts.get("sheetName") or wb.sheetnames[0]
    if name not in wb.sheetnames:
        raise JSError(f'Spreadsheet does not contain sheet called "{name}"!')
    grid = [list(r) for r in wb[name].iter_rows(values_only=True)]
    fd = format_dates and not raw
    defval = "" if opts.get("includeEmptyCells") else U
    if not grid:
        return []
    if not header:
        rows = []
        for r in grid:
            vals = [_cell(v, fd) if v is not None else (defval if defval is not U else None) for v in r]
            while vals and vals[-1] is None:
                vals.pop()
            if any(v is not None and v != "" for v in r):
                rows.append(vals)
        return rows
    heads: list[str] = []
    seen: dict[str, int] = {}
    for v in grid[0]:
        h = "__EMPTY" if v is None or v == "" else to_str(_cell(v, fd))
        if h in seen:
            seen[h] += 1
            h = f"{h}_{seen[h]}"
        else:
            seen[h] = 0
        heads.append(h)
    out = []
    for r in grid[1:]:
        row: dict = {}
        blank = True
        for h, v in zip(heads, r):
            if v is None or v == "":
                if defval is not U:
                    row[h] = ""
                continue
            row[h] = _cell(v, fd)
            blank = False
        if not blank:
            out.append(row)
    return out


def _pdf(ctx: NodeContext, items: list[Item], params: dict) -> list[Item]:
    from pypdf import PdfReader

    out = []
    for i, item in enumerate(items):
        opts = _p(ctx, params, "options", items, i, {}) or {}
        prop = _p(ctx, params, "binaryPropertyName", items, i, "data")
        b = B.assert_binary(item, prop)
        reader = PdfReader(io.BytesIO(B.buffer_of(b)))
        if reader.is_encrypted:
            if reader.decrypt(opts.get("password") or "") == 0:
                raise JSError("No password given" if not opts.get("password") else "Incorrect Password")
        n = len(reader.pages)
        max_pages = opts.get("maxPages")
        pages: list[str] = []
        if max_pages != 0:
            count = int(max_pages) if max_pages and max_pages < n else n
            pages = [(reader.pages[k].extract_text() or "") for k in range(count)]
        join = opts.get("joinPages", True)
        meta = reader.metadata or {}
        info: dict[str, Any] = {"PDFFormatVersion": reader.pdf_header.replace("%PDF-", "")}
        for k, v in meta.items():
            info[k.lstrip("/")] = to_str(v)
        data = {"numpages": n, "numrender": n, "info": info, "text": "\n\n".join(pages) if join is not False else pages,
                "version": "pypdf"}
        keep = opts.get("keepSource")
        new_json = {**copy.deepcopy(item.json), **data} if keep and keep != "binary" else data
        out.append(ctx.new_item(new_json, item, binary=_keep_binary(item, prop, keep)))
    return out


# ----------------------------------------------------------------------------- Convert to File
async def convert_to_file(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    op = _p(ctx, params, "operation", items, 0, "csv")
    if op in ("csv", "xlsx"):
        return [_to_spreadsheet(ctx, items, params, op)]
    if op == "toJson":
        return [_to_json(ctx, items, params)]
    if op in ("toBinary", "toText"):
        out = []
        for i, item in enumerate(items):
            opts = _p(ctx, params, "options", items, i, {}) or {}
            prop = _p(ctx, params, "binaryPropertyName", items, i, "data")
            source = _p(ctx, params, "sourceProperty", items, i, "")
            if op == "toText":
                b = _from_json(item.json, source, opts.get("fileName") or "file.txt", "text/plain", False, False, opts)
            else:
                is_b64 = opts.get("dataIsBase64") is not False if version == 1 else True
                b = _from_json(item.json, source, opts.get("fileName"), opts.get("mimeType"), is_b64, version >= 1.2, opts)
            out.append(ctx.new_item({}, item, binary={prop: b}))
        return [out]
    raise Unsupported(f"Convert to File operation '{op}'")


def _from_json(data: Any, source: str, file_name: Any, mime: Any, is_b64: bool, strict: bool, opts: dict) -> dict:
    """utils/binary.ts createBinaryFromJson."""
    value = lodash.get(data, source) if source else data
    if value is U:
        raise JSError(f'The value in "{source}" is not set')
    if not is_b64:
        text = value
        if isinstance(value, (dict, list)):
            mime = "application/json"
            text = json_stringify(value, None, 2 if opts.get("format") else None)
        buf = B.encode(text, opts.get("encoding"), bool(opts.get("addBOM")))
    else:
        bad = JSError(f'The value in "{source}" is not valid Base64 data')
        if isinstance(value, list):
            if strict and not all(isinstance(x, int) and 0 <= x <= 255 for x in value):
                raise bad
            buf = bytes(int(x) & 0xFF for x in value)
        elif isinstance(value, dict) and value.get("type") == "Buffer" and isinstance(value.get("data"), list):
            if strict and not all(isinstance(x, int) and 0 <= x <= 255 for x in value["data"]):
                raise bad
            buf = bytes(int(x) & 0xFF for x in value["data"])
        else:
            if not isinstance(value, str):
                raise bad
            import re

            enc = value.strip()
            if re.match(r"^data:", enc, re.I):
                m = re.match(r"^data:([^;,]*)(?:;[^;,]*)*;base64,([\s\S]*)$", enc, re.I)
                if m:
                    mime = mime or m.group(1) or None
                    enc = m.group(2)
                elif strict:
                    raise bad
            if strict:
                enc = re.sub(r"\s", "", enc)
                m = re.match(r"^([A-Za-z0-9+/_-]*)(={0,2})$", enc)
                if not m or len(m.group(1)) % 4 == 1 or (m.group(2) and (len(enc) % 4 != 0 or len(m.group(1)) % 4 == 0)):
                    raise bad
            buf = B.node_base64(enc)
    b = B.prepare(buf, file_name or None, mime or None)
    if not b.get("fileName"):
        b["fileName"] = f"file.{b['fileExtension']}" if b.get("fileExtension") else "file"
    return b


def _to_json(ctx: NodeContext, items: list[Item], params: dict) -> list[Item]:
    mode = _p(ctx, params, "mode", items, 0, "once")
    if mode == "once":
        opts = _p(ctx, params, "options", items, 0, {}) or {}
        prop = _p(ctx, params, "binaryPropertyName", items, 0, "data")
        b = _from_json([it.json for it in items], "", opts.get("fileName"), "application/json", False, False, opts)
        return [ctx.new_item({}, items[0] if items else None, binary={prop: b})]
    out = []
    for i, item in enumerate(items):
        opts = _p(ctx, params, "options", items, i, {}) or {}
        prop = _p(ctx, params, "binaryPropertyName", items, i, "data")
        out.append(ctx.new_item({}, item, binary={prop: _from_json(item.json, "", opts.get("fileName"), "application/json", False, False, opts)}))
    return out


def flatten(data: dict) -> dict:
    """utils/utilities.ts flattenObject."""
    out: dict = {}
    for k, v in data.items():
        if isinstance(v, (dict, list)):
            inner = flatten(dict(enumerate(v)) if isinstance(v, list) else v)
            for k2, v2 in inner.items():
                if v2 is not U:
                    out[f"{k}.{k2}"] = v2
        else:
            out[str(k)] = v
    return out


def _csv_cell(v: Any, fs: str) -> str:
    """SheetJS sheet_to_csv: quoted when the text has the separator, a quote or a line break;
    booleans are TRUE/FALSE."""
    if v is None or v is U:
        return ""
    if isinstance(v, bool):
        s = "TRUE" if v else "FALSE"
    else:
        s = to_str(v)
    if any(c in s for c in (fs, '"', "\n", "\r")):
        s = '"' + s.replace('"', '""') + '"'
    return s


def _to_spreadsheet(ctx: NodeContext, items: list[Item], params: dict, op: str) -> list[Item]:
    """utils/binary.ts convertJsonToSpreadsheetBinary (SheetJS json_to_sheet + write)."""
    opts = _p(ctx, params, "options", items, 0, {}) or {}
    prop = _p(ctx, params, "binaryPropertyName", items, 0, "data")
    rows = [flatten(it.json) for it in items]
    heads: list[str] = []
    for r in rows:
        for k in r:
            if k not in heads:
                heads.append(k)
    header = opts.get("headerRow") is not False
    table: list[list[Any]] = ([heads] if header else []) + [[r.get(h) for h in heads] for r in rows]
    if op == "csv":
        fs = opts.get("delimiter") or ","
        text = "\n".join(fs.join(_csv_cell(v, fs) for v in row) for row in table)
        buf = b"\xef\xbb\xbf" + text.encode("utf-8")
    else:
        from openpyxl import Workbook

        wb = Workbook()
        ws = wb.active
        ws.title = opts.get("sheetName") or "Sheet"
        for row in table:
            ws.append([v if isinstance(v, (int, float, str, bool)) or v is None else to_str(v) for v in row])
        bio = io.BytesIO()
        wb.save(bio)
        buf = bio.getvalue()
    name = opts["fileName"] if "fileName" in opts else f"File.{op}"
    b = B.prepare(buf, name or None)
    return [ctx.new_item({}, items[0] if items else None, binary={prop: b})]
