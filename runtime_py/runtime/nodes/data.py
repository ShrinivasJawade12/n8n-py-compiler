"""Data nodes: Edit Fields (Set), Split Out, Code (compiled)."""
from __future__ import annotations

import copy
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
                    set_path(base, name, to_json_value(_convert(val, typ, name, ignore)), dot)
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
    out: list[Item] = []
    for i, it in enumerate(inputs[0]):
        fields = [f.strip() for f in to_str(ctx.param(params, "fieldToSplitOut", it, i, "")).split(",") if f.strip()]
        include = ctx.param(params, "include", it, i, "noOtherFields")
        dest = to_str(ctx.param(params, "options.destinationFieldName", it, i, ""))
        if not fields:
            raise JSError("No field to split out was specified")
        values = []
        for f in fields:
            v = get_path(it.json, f)
            if v is U:
                raise JSError(f"The field '{f}' wasn't found in input item {i}")
            values.append(v)
        rows = values[0] if isinstance(values[0], list) else ([values[0]] if not isinstance(values[0], dict) else [values[0]])
        for row in rows:
            if include == "allOtherFields":
                base = {k: v for k, v in it.json.items() if k not in fields}
            elif include == "selectedOtherFields":
                keep = [x.strip() for x in to_str(ctx.param(params, "fieldsToInclude", it, i, "")).split(",") if x.strip()]
                base = {k: it.json[k] for k in keep if k in it.json}
            else:
                base = {}
            if isinstance(row, dict) and not dest:
                base.update(row)
            else:
                base[dest or fields[0].split(".")[-1]] = row
            out.append(ctx.new_item(base, it))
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
