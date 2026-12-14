"""Data nodes: Edit Fields (Set), Split Out, Code (compiled)."""
from __future__ import annotations

import copy
import re
import json
import math
from typing import Any, Callable

from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, is_num, to_json_value, to_num, to_str, truthy

Outputs = list[list[Item]]


def set_path(obj: dict, path: str, value: Any, dot: bool) -> None:
    if not dot or "." not in path:
        obj[path] = value
        return
    parts = path.split(".")
    cur = obj
    for p in parts[:-1]:
        nxt = cur.get(p)
        if not isinstance(nxt, dict):
            nxt = {}
            cur[p] = nxt
        cur = nxt
    cur[parts[-1]] = value


def get_path(obj: Any, path: str) -> Any:
    cur = obj
    for p in path.split("."):
        if isinstance(cur, dict) and p in cur:
            cur = cur[p]
        elif isinstance(cur, list) and p.isdigit() and int(p) < len(cur):
            cur = cur[int(p)]
        else:
            return U
    return cur


def _convert(v: Any, typ: str, name: str, ignore_errors: bool) -> Any:
    if typ in ("string", "stringValue"):
        if isinstance(v, (dict, list)):
            return json.dumps(to_json_value(v), ensure_ascii=False, separators=(",", ":"))
        return "" if v is U or v is None else to_str(v)
    if typ in ("number", "numberValue"):
        if is_num(v):
            return v
        n = to_num(v)
        if isinstance(n, float) and math.isnan(n):
            if ignore_errors:
                return v
            raise JSError(f"'{name}' expects a number but we got '{to_str(v)}'")
        return n
    if typ in ("boolean", "booleanValue"):
        if isinstance(v, bool):
            return v
        s = to_str(v).strip().lower()
        if s in ("true", "1"):
            return True
        if s in ("false", "0", ""):
            return False
        if ignore_errors:
            return v
        raise JSError(f"'{name}' expects a boolean but we got '{to_str(v)}'")
    if typ in ("array", "arrayValue", "object", "objectValue"):
        want = list if typ.startswith("array") else dict
        if isinstance(v, want):
            return v
        if isinstance(v, str):
            try:
                p = json.loads(v)
                if isinstance(p, want):
                    return p
            except ValueError:
                pass
        if ignore_errors:
            return v
        raise JSError(f"'{name}' expects an {typ.replace('Value', '')} but we got '{to_str(v)}'")
    return v


def _assign(v: Any, typ: str, name: str, ignore: bool, version: float) -> Any:
    """n8n Set v3 `validateEntry`: 3.2+ keeps null/undefined as null for every type; 3.1 rejects
    them for strings; `dateTime` values are parsed (3.5+ serialises them to JSON-safe ISO
    strings, which is also how they leave the node in earlier versions)."""
    if version >= 3.2 and (v is None or v is U):
        return None
    if version > 3 and typ in ("string", "stringValue") and (v is None or v is U):
        if ignore:
            return None
        raise JSError(f"'{name}' expects a string but we got {'null' if v is None else 'undefined'}")
    if typ == "dateTime":
        from ..jsobjects import DateTime, _parse_date

        if isinstance(v, DateTime):
            return v.toISO()
        try:
            return _parse_date(v).toISO()
        except Unsupported:
            if ignore:
                return v
            if isinstance(v, str):
                raise Unsupported(f"Edit Fields: date '{v}' is not ISO 8601 (other formats n8n accepts are not implemented)") from None
            raise JSError(f"'{name}' expects a dateTime but we got {to_str(v)}") from None
    return _convert(v, typ, name, ignore)


async def set_(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    opts = params.get("options") or {}
    for i, it in enumerate(inputs[0]):
        dot = truthy(ctx.resolve(opts.get("dotNotation", True), it, i))
        ignore = truthy(ctx.resolve(opts.get("ignoreConversionErrors", False), it, i))
        if version >= 3:
            mode = ctx.param(params, "mode", it, i, "manual")
            if version >= 3.3:
                include_other = truthy(ctx.param(params, "includeOtherFields", it, i, False))
                include = ctx.param(params, "include", it, i, "all") if include_other else "none"
            else:
                include = ctx.param(params, "include", it, i, "all")
            base = _included(ctx, params, it, i, include)
            if mode == "raw":
                raw = ctx.param(params, "jsonOutput", it, i, "{}")
                obj = json.loads(raw) if isinstance(raw, str) else raw
                if not isinstance(obj, dict):
                    raise JSError("The 'JSON Output' in item 0 does not contain a valid JSON object")
                for k, v in obj.items():
                    set_path(base, k, v, dot)
            elif mode == "manual":
                rows = ((params.get("assignments") or {}).get("assignments") or []) if version >= 3.3 else _v3_fields(params)
                for row in rows:
                    name = to_str(ctx.resolve(row.get("name", ""), it, i))
                    val = ctx.resolve(row.get("value"), it, i)
                    typ = row.get("type", "string")
                    set_path(base, name, to_json_value(_assign(val, typ, name, ignore, version)), dot)
            else:
                raise Unsupported(f"Edit Fields mode '{mode}'")
        else:
            keep_only = truthy(ctx.param(params, "keepOnlySet", it, i, False))
            base = {} if keep_only else json.loads(json.dumps(it.json))
            values = params.get("values") or {}
            for typ in ("boolean", "number", "string"):
                for row in values.get(typ) or []:
                    name = to_str(ctx.resolve(row.get("name", "propertyName"), it, i))
                    val = ctx.resolve(row.get("value", "" if typ == "string" else (0 if typ == "number" else False)), it, i)
                    set_path(base, name, to_json_value(_convert(val, typ, name, True)), dot)
        binary = it.binary if _keeps_binary(ctx, opts, version, it, i) else None
        out.append(Item(base, binary, ctx.spec.name, it))
    return [out]


def _v3_fields(params: dict) -> list[dict]:
    rows = (params.get("fields") or {}).get("values") or []
    out = []
    for r in rows:
        typ = r.get("type", "stringValue")
        out.append({"name": r.get("name", ""), "value": r.get(typ if typ in r else "stringValue", ""), "type": typ})
    return out


def _keeps_binary(ctx: NodeContext, opts: dict, version: float, it: Item, i: int) -> bool:
    if version >= 3.4:
        return not truthy(ctx.resolve(opts.get("stripBinary", True), it, i))
    return truthy(ctx.resolve(opts.get("includeBinary", False), it, i))


def _included(ctx: NodeContext, params: dict, it: Item, i: int, include: str) -> dict:
    src = json.loads(json.dumps(it.json))
    if include in ("all",):
        return src
    if include == "none":
        return {}
    names = [x.strip() for x in to_str(ctx.param(params, "includeFields" if include == "selected" else "excludeFields", it, i, "")).split(",") if x.strip()]
    if include == "selected":
        return {k: src[k] for k in names if k in src}
    if include == "except":
        return {k: v for k, v in src.items() if k not in names}
    raise Unsupported(f"Edit Fields include '{include}'")


async def split_out(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    """Split Out 1.0/1.1, following n8n's SplitOut.node.ts.

    A field that is missing yields no items for that input item (n8n only adds a hint).
    1.1: destination field names are paths (`a.b`) unless "Disable Dot Notation" is on."""
    out: list[Item] = []
    for i, it in enumerate(inputs[0]):
        raw = ctx.param(params, "fieldToSplitOut", it, i, "")
        names = raw if isinstance(raw, list) else to_str(raw).split(",")
        fields = [re.sub(r"^\$json\.", "", to_str(f).strip()) for f in names if to_str(f).strip()]
        if not fields:
            raise JSError("No fields specified")
        opts = ctx.param(params, "options", it, i, {}) or {}
        no_dot = truthy(opts.get("disableDotNotation", False))
        dests = [d.strip() for d in to_str(opts.get("destinationFieldName", "") or "").split(",") if d.strip()]
        if dests and len(dests) != len(fields):
            raise JSError("If multiple fields to split out are given, the same number of destination fields must be given")
        paths = version >= 1.1 and not no_dot and bool(dests)
        include = ctx.param(params, "include", it, i, "noOtherFields")
        multi = len(fields) > 1
        rows: list[dict] = []
        binaries: list[dict] = []
        writes: list[list[tuple[str, Any]]] = []

        def put(idx: int, field: str, value: Any) -> None:
            if paths:
                while len(writes) <= idx:
                    writes.append([])
                writes[idx].append((field, copy.deepcopy(value)))
            else:
                rows[idx][field] = value

        for k, f in enumerate(fields):
            dest = dests[k] if k < len(dests) else ""
            name = dest or f
            if f == "$binary":
                entity: Any = [{key: v} for key, v in (it.binary or {}).items()]
            else:
                entity = get_path(it.json, f) if not no_dot else it.json.get(f, U)
                if entity is U:
                    entity = []
                if not isinstance(entity, (dict, list)) or entity is None:
                    entity = [entity]
                if isinstance(entity, dict):
                    entity = list(entity.values())
            for idx, element in enumerate(entity):
                while len(rows) <= idx:
                    rows.append({})
                    binaries.append({})
                if f == "$binary":
                    binaries[idx].update(element)
                    continue
                if isinstance(element, dict) and include == "noOtherFields" and dest == "" and not multi:
                    rows[idx].update(element)
                else:
                    put(idx, name, element)
        for idx, row in enumerate(rows):
            data = row
            if include == "allOtherFields":
                base = copy.deepcopy(it.json)
                for f in fields:
                    if no_dot or "." not in f:
                        base.pop(f, None)
                    else:
                        parent = get_path(base, f.rsplit(".", 1)[0])
                        if isinstance(parent, dict):
                            parent.pop(f.rsplit(".", 1)[1], None)
                data = {**base, **row}
            elif include == "selectedOtherFields":
                raw_keep = ctx.param(params, "fieldsToInclude", it, i, "")
                keep = [to_str(x).strip() for x in (raw_keep if isinstance(raw_keep, list) else to_str(raw_keep).split(",")) if to_str(x).strip()]
                if not keep:
                    raise JSError("No fields specified")
                for k in keep:
                    v = it.json.get(k, U) if no_dot else get_path(it.json, k)
                    if v is not U:  # n8n sets `undefined`, which JSON output drops
                        row[k] = v
                data = row
            if idx < len(writes) and writes[idx]:
                data = copy.deepcopy(data)
                for field, value in writes[idx]:
                    set_path(data, field, value, True)
            binary = binaries[idx] or (it.binary if truthy(opts.get("includeBinary", False)) and it.binary else None)
            out.append(Item(data, binary or None, ctx.spec.name, it))
    return [out]


async def code(ctx: NodeContext, inputs: Outputs, params: dict, version: float, body: Callable[..., Any], mode: str) -> Outputs:
    """Run a translated Code-node body. `body(c)` is async and returns what the JS returned.

    The code works on deep copies of the input items (as in n8n), so mutating `item.json`
    never changes another node's output.
    """
    from ..context import ExprContext
    from ..jsvalues import await_

    originals = inputs[0] if inputs else []
    items = [Item(copy.deepcopy(it.json), copy.deepcopy(it.binary), it.node, it.parent) for it in originals]
    out: list[Item] = []

    async def run_body(item: Item | None, i: int) -> Any:
        return await await_(body(ExprContext(ctx.ex, ctx.spec.name, item, i, items)))

    if mode == "runOnceForEachItem":
        for i, it in enumerate(items):
            r = await run_body(it, i)
            if r is U or r is None:
                continue
            if isinstance(r, list) or not isinstance(r, dict):
                raise JSError("Code doesn't return a single object (an array was returned)" if isinstance(r, list) else "Code doesn't return an object")
            out.append(_to_item(ctx, r, originals[i]))
        return [out]
    r = await run_body(items[0] if items else None, 0)
    if r is U or r is None:
        return [[]]
    rows = r if isinstance(r, list) else [r]
    for k, row in enumerate(rows):
        if not isinstance(row, dict):
            raise JSError("Code doesn't return items properly: please return an array of objects, one for each item you would like to output.")
        out.append(_to_item(ctx, row, originals[k] if k < len(originals) else (originals[0] if len(originals) == 1 else None)))
    return [out]


def _to_item(ctx: NodeContext, row: dict, parent: Item | None) -> Item:
    """n8n normalises returned rows: `{json: {...}}` stays, a bare object is wrapped."""
    if "json" in row:
        if not isinstance(row["json"], dict):
            raise JSError("A 'json' property isn't an object")
        binary = row.get("binary")
        return Item(to_json_value(row["json"]), to_json_value(binary) if isinstance(binary, dict) else None, ctx.spec.name, parent)
    return Item(to_json_value(row), None, ctx.spec.name, parent)
