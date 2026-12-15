"""Transform nodes: Aggregate, Limit, Sort, Remove Duplicates (n8n 2.50.11
packages/nodes-base/nodes/Transform). Parameters are read for item 0, as n8n does."""
from __future__ import annotations

import random
from typing import Any

from .. import lodash
from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, to_json_value, typeof

Outputs = list[list[Item]]


def _p(ctx: NodeContext, params: dict, path: str, items: list[Item], default: Any) -> Any:
    return to_json_value(ctx.param(params, path, items[0] if items else None, 0, default))


def _fields(value: Any, what: str) -> list[str]:
    """n8n `prepareFieldsArray`."""
    if isinstance(value, str):
        return [f.strip() for f in value.split(",") if f.strip() != ""]
    if isinstance(value, list):
        return value
    raise JSError(f"The '{what}' parameter must be a string of fields separated by commas or an array of strings.")


def _own(obj: dict, path: str, no_dot: bool) -> Any:
    """n8n `getOwnValue`."""
    if no_dot:
        return obj.get(path, U)
    return lodash.get(obj, path) if lodash.has(obj, path) else U


def _pass(ctx: NodeContext, it: Item) -> Item:
    return ctx.new_item(it.json, it)


# ----------------------------------------------------------------------------- Limit
async def limit(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    n = _p(ctx, params, "maxItems", items, 1)
    keep = _p(ctx, params, "keep", items, "firstItems")
    if n > len(items):
        return [[_pass(ctx, it) for it in items]]
    n = int(n)
    picked = items[:n] if keep == "firstItems" else items[len(items) - n:]
    return [[_pass(ctx, it) for it in picked]]


# ----------------------------------------------------------------------------- Aggregate
async def aggregate(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    mode = _p(ctx, params, "aggregate", items, "aggregateIndividualFields")
    opts = _p(ctx, params, "options", items, {}) or {}
    no_dot = bool(opts.get("disableDotNotation", False))
    sources: list[int]
    if mode == "aggregateIndividualFields":
        keep_missing, merge = bool(opts.get("keepMissing", False)), bool(opts.get("mergeLists", False))
        fields = (_p(ctx, params, "fieldsToAggregate", items, {}) or {}).get("fieldToAggregate") or []
        if not fields:
            raise JSError("No fields specified")
        values: dict[str, list] = {}
        used: list[str] = []
        for f in fields:
            src, rename, out_name = f.get("fieldToAggregate", ""), f.get("renameField", False), f.get("outputFieldName", "")
            name = out_name if rename else src
            if name in used:
                raise JSError(f"The '{name}' output field is used more than once")
            used.append(name)
            key = out_name or (src.split(".")[-1] if not no_dot and "." in src else src)
            if src == "":
                continue
            values[key] = []
            for it in items:
                v = _own(it.json, src, no_dot)
                if not keep_missing:
                    if isinstance(v, list):
                        v = [e for e in v if e is not None]
                    elif v is None or v is U:
                        continue
                if isinstance(v, list) and merge:
                    values[key].extend(v)
                else:
                    values[key].append(None if v is U else v)
        out: dict = {}
        for k, v in values.items():
            if no_dot:
                out[k] = v
            else:
                lodash.set_(out, k, v)
        sources = list(range(len(items)))
    else:
        dest = _p(ctx, params, "destinationFieldName", items, "data")
        exclude = _fields(_p(ctx, params, "fieldsToExclude", items, ""), "Fields To Exclude")
        include = _fields(_p(ctx, params, "fieldsToInclude", items, ""), "Fields To Include")
        rows: list[dict] = []
        sources = []
        for idx, it in enumerate(items):
            if exclude or include:
                keys = [k for k in it.json if not (exclude and k in exclude) and not (include and k not in include)]
                row = {k: it.json[k] for k in keys}
                if not row:
                    continue
            else:
                row = it.json
            rows.append(row)
            sources.append(idx)
        out = {dest: rows}
    binary: dict = {}
    if opts.get("includeBinaries"):
        seen: list[tuple] = []
        for idx in sources:
            for k, b in (items[idx].binary or {}).items():
                sig = (b.get("mimeType"), b.get("fileType"), b.get("fileSize"), b.get("fileExtension"))
                if opts.get("keepOnlyUnique"):
                    if sig in seen:
                        continue
                    seen.append(sig)
                key, n = k, 1
                while key in binary:
                    key, n = f"{k}_{n}", n + 1
                binary[key] = b
    # One output item paired with every source item; a single parent is kept for `.item` lookups.
    parent = items[sources[0]] if len(sources) == 1 else None
    return [[ctx.new_item(out, parent, binary)]]


# ----------------------------------------------------------------------------- Sort
def _sort_value(obj: dict, name: str, no_dot: bool) -> Any:
    v = lodash.get(obj, name) if not no_dot else obj.get(name, U)
    return v.lower() if isinstance(v, str) else v


async def sort(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = list(inputs[0])
    kind = _p(ctx, params, "type", items, "simple")
    no_dot = bool((_p(ctx, params, "options", items, {}) or {}).get("disableDotNotation", False))
    if kind == "random":
        random.shuffle(items)  # n8n's output order is random too
        return [[_pass(ctx, it) for it in items]]
    if kind != "simple":
        raise Unsupported("Sort with custom code")
    fields = (_p(ctx, params, "sortFieldsUi", items, {}) or {}).get("sortField") or []
    if not fields:
        raise JSError("No sorting specified. Please add a field to sort by")
    for f in fields:
        name = f.get("fieldName", "")
        found = any((lodash.get(it.json, name) is not U) if not no_dot else (name in it.json) for it in items)
        if not found:
            raise JSError(f"Couldn't find the field '{name}' in the input data")
    spec = [(f.get("fieldName", ""), 1 if f.get("order", "ascending") == "ascending" else -1) for f in fields]

    def cmp(a: Item, b: Item) -> int:
        for name, d in spec:
            x, y = _sort_value(a.json, name, no_dot), _sort_value(b.json, name, no_dot)
            if not lodash.is_equal(x, y):
                return -d if lodash.lt(x, y) else d
        return 0

    return [[_pass(ctx, it) for it in lodash.js_sort(items, cmp)]]


# ----------------------------------------------------------------------------- Remove Duplicates
def _validate(items: list[dict], keys: list[str], no_dot: bool, version: float) -> None:
    """n8n RemoveDuplicates `validateInputData` (runs on the sorted items, as n8n does)."""
    for key in keys:
        typ = None
        for i, j in enumerate(items):
            if key == "":
                raise JSError("Name of field to compare is blank")
            v = lodash.get(j, key) if not no_dot else j.get(key, U)
            if v is None and version > 1:
                continue
            if v is U:
                raise JSError(f"'{key}' field is missing from some input items")
            if typ is not None and typ != typeof(v):
                raise JSError(f"'{key}' isn't always the same type")
            typ = typeof(v)


async def remove_duplicates(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    if version >= 2 and _p(ctx, params, "operation", items, "removeDuplicateInputItems") != "removeDuplicateInputItems":
        raise Unsupported("Remove Duplicates across executions (needs n8n's deduplication store)")
    if not items:
        return [[]]
    compare = _p(ctx, params, "compare", items, "allFields")
    opts = _p(ctx, params, "options", items, {}) or {}
    no_dot, remove_other = bool(opts.get("disableDotNotation", False)), bool(opts.get("removeOtherFields", False))

    def keys_of(j: dict) -> list[str]:
        return list(j) if no_dot else list(lodash.flatten_keys(j))

    keys: list[str] = keys_of(items[0].json)
    for it in items:
        keys += [k for k in keys_of(it.json) if k not in keys]
    if compare == "allFieldsExcept":
        excl = _fields(_p(ctx, params, "fieldsToExclude", items, ""), "Fields To Exclude")
        if not excl:
            raise JSError("No fields specified. Please add a field to exclude from comparison")
        if not no_dot:
            keys = keys_of(items[0].json)
        keys = [k for k in keys if k not in excl]
    elif compare == "selectedFields":
        sel = _fields(_p(ctx, params, "fieldsToCompare", items, ""), "Fields To Compare")
        if not sel:
            raise JSError("No fields specified. Please add a field to compare on")
        keys = [k.strip() for k in sel]

    def val(j: dict, k: str) -> Any:
        return lodash.get(j, k) if not no_dot else j.get(k, U)

    def cmp(a: tuple[int, dict], b: tuple[int, dict]) -> int:
        for k in keys:
            x, y = val(a[1], k), val(b[1], k)
            if not lodash.is_equal(x, y):
                return -1 if lodash.lt(x, y) else 1
        return 0

    ordered = lodash.js_sort(list(enumerate(it.json for it in items)), cmp)
    _validate([j for _, j in ordered], keys, no_dot, version)
    removed: set[int] = set()
    keep = ordered[0]
    for cur in ordered[1:]:
        if all(lodash.is_equal(val(cur[1], k), val(keep[1], k)) for k in keys):
            removed.add(cur[0])
        else:
            keep = cur
    kept = [it for i, it in enumerate(items) if i not in removed]
    if remove_other:
        # n8n pairs each output with the *input* at the same position (not its source item).
        return [[ctx.new_item(lodash.pick(it.json, keys), items[i], {}) for i, it in enumerate(kept)]]
    return [[_pass(ctx, it) for it in kept]]


# ----------------------------------------------------------------------------- Summarize
_PREFIX = {"append": "appended_", "average": "average_", "concatenate": "concatenated_", "count": "count_",
           "countUnique": "unique_count_", "max": "max_", "min": "min_", "sum": "sum_"}


def _empty(v: Any) -> bool:
    return v is U or v is None or v == "" and isinstance(v, str)


def _norm_name(name: str) -> str:
    import re

    return re.sub(r"[ .]", "_", re.sub(r'[\][\"]', "", name))


def _summ(rows: list[dict], entry: dict, get: Any) -> Any:
    from ..jsvalues import gt, json_stringify, lt, norm, to_str

    agg, field = entry.get("aggregation", "count"), entry.get("field", "")
    data = list(rows)
    if agg in ("average", "sum"):
        data = [r for r in data if typeof(get(r, field)) == "number" and not _empty(get(r, field))]
    if agg == "append":
        if not entry.get("includeEmpty"):
            data = [r for r in data if not _empty(get(r, field))]
        return [get(r, field) for r in data]
    if agg == "concatenate":
        sep = entry.get("customSeparator") if entry.get("separateBy", ",") == "other" else entry.get("separateBy", ",")
        if not entry.get("includeEmpty"):
            data = [r for r in data if not _empty(get(r, field))]
        parts = []
        for r in data:
            v = get(r, field)
            if typeof(v) == "object":
                v = json_stringify(v)
            if v is U:
                v = "undefined"
            parts.append("" if v is None or v is U else to_str(v))
        return ("," if sep is U or sep is None else to_str(sep)).join(parts)
    if agg == "average":
        if not data:
            return None
        total: Any = 0
        for r in data:
            total += get(r, field)
        return norm(total / len(data))
    if agg == "sum":
        total = 0
        for r in data:
            total += get(r, field)
        return norm(total) if isinstance(total, float) else total
    if agg in ("min", "max"):
        best: Any = U
        for r in data:
            v = get(r, field)
            if v is not U and v is not None and not (isinstance(v, str) and v == ""):
                if best is U or (lt(v, best) if agg == "min" else gt(v, best)):
                    best = v
        return None if best is U else best
    if agg == "countUnique":
        vals = [get(r, field) for r in data]
        if not entry.get("includeEmpty"):
            vals = [v for v in vals if not _empty(v)]
        return len({lodash.SameValueZero(v) for v in vals})
    if not entry.get("includeEmpty"):
        return len([r for r in data if not _empty(get(r, field))])
    return len(data)


def _summ_group(rows: list[dict], fields: list[dict], opts: dict, get: Any) -> dict:
    out = {_norm_name(f"{_PREFIX.get(f.get('aggregation', 'count'), 'count_')}{f.get('field', '')}"): _summ(rows, f, get) for f in fields}
    return {"returnData": out, "paired": [r["_itemIndex"] for r in rows]}


def _split(keys: list[str], rows: list[dict], fields: list[dict], opts: dict, get: Any, as_string: bool) -> Any:
    from ..jsvalues import json_stringify, to_str

    if not keys:
        return _summ_group(rows, fields, opts, get)
    first, rest = keys[0], keys[1:]
    groups: dict[lodash.SameValueZero, list[dict]] = {}
    for r in rows:
        v = get(r, first)
        if truthy_obj(v):
            v = json_stringify(v)
        if as_string:
            v = to_str(v)
        if opts.get("skipEmptySplitFields") and _empty(v):
            continue
        groups.setdefault(lodash.SameValueZero(v), []).append(r)
    return {"field": first, "splits": [(k.v, _split(rest, g, fields, opts, get, as_string)) for k, g in groups.items()]}


def truthy_obj(v: Any) -> bool:
    return isinstance(v, (dict, list))


def _flat_object(res: dict) -> dict:
    from ..jsvalues import to_str

    if "splits" in res:
        return lodash.js_object([(to_str(k), _flat_object(v)) for k, v in res["splits"]])
    return res["returnData"]


def _flat_array(res: dict) -> list[dict]:
    if "splits" not in res:
        return [res]
    out = []
    for value, inner in res["splits"]:
        for v in _flat_array(inner):
            if value is not U:  # an undefined group key is dropped from the JSON
                v["returnData"][_norm_name(res["field"])] = value
            else:
                v["returnData"].pop(_norm_name(res["field"]), None)
            out.append(v)
    return out


async def summarize(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    rows = [{**it.json, "_itemIndex": i} for i, it in enumerate(items)]
    opts = _p(ctx, params, "options", items, {}) or {}
    keys = [k.strip() for k in str(_p(ctx, params, "fieldsToSplitBy", items, "")).split(",") if k.strip()]
    fields = (_p(ctx, params, "fieldsToSummarize", items, {}) or {}).get("values")
    if fields is None:
        fields = [{"aggregation": "count", "field": ""}]
    if not [f for f in fields if f.get("field", "") != ""]:
        raise JSError("You need to add at least one aggregation to 'Fields to Summarize' with non empty 'Field'")
    no_dot = bool(opts.get("disableDotNotation"))

    def get(r: dict, f: str) -> Any:
        return r.get(f, U) if no_dot else lodash.get(r, f)

    result = _split(keys, rows, fields, opts, get, version == 1)
    for f in fields:
        if f.get("field", "") and not any(get(r, f["field"]) is not U for r in rows):
            if not (version > 1 or opts.get("continueIfFieldNotFound")):
                raise JSError(f"The field '{f['field']}' does not exist in any items")
    if opts.get("outputFormat") == "singleItem":
        parent = items[0] if len(items) == 1 else None
        return [[ctx.new_item(_flat_object(result), parent, {})]]
    out = []
    for g in _flat_array(result):
        paired = g["paired"]
        out.append(ctx.new_item(g["returnData"], items[paired[0]] if len(paired) == 1 else None, {}))
    return [out]
