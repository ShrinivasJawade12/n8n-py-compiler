"""n8n condition evaluation (IF v2, Filter v2, Switch v3 "filter" parameters, and IF v1)."""
from __future__ import annotations

import datetime as _dt
import math
import re
from typing import Any, Optional

from ..engine import NodeContext
from ..items import Item
from ..jsobjects import DateTime
from ..jsvalues import U, JSError, Unsupported, is_num, loose_eq, to_num, to_str, truthy


class ConditionTypeError(JSError):
    """n8n's strict type validation failure ("Wrong type: ...")."""


def _is_empty(v: Any) -> bool:
    return v is None or v is U or v == "" or (isinstance(v, (list, dict)) and len(v) == 0)


def _coerce(v: Any, typ: str, strict: bool, side: str) -> Any:
    """Validate/convert an operand like n8n's validateFieldType."""
    if v is None or v is U:
        return v
    if typ == "string":
        if isinstance(v, str):
            return v
        if strict:
            raise ConditionTypeError(f"Wrong type: '{to_str(v)}' is a {type_name(v)} but was expecting a string [condition {side}]")
        return to_str(v) if not isinstance(v, (dict, list)) else _json(v)
    if typ == "number":
        if is_num(v):
            return v
        n = to_num(v) if isinstance(v, (str, bool)) else math.nan
        if strict or (isinstance(n, float) and math.isnan(n)):
            raise ConditionTypeError(f"Wrong type: '{to_str(v)}' is a {type_name(v)} but was expecting a number [condition {side}]")
        return n
    if typ == "boolean":
        if isinstance(v, bool):
            return v
        if not strict:
            s = to_str(v).strip().lower()
            if s in ("true", "1", "yes"):
                return True
            if s in ("false", "0", "no"):
                return False
            return truthy(v)  # n8n: loose validation falls back to Boolean(value)
        raise ConditionTypeError(f"Wrong type: '{to_str(v)}' is a {type_name(v)} but was expecting a boolean [condition {side}]")
    if typ == "dateTime":
        if isinstance(v, DateTime):
            return v.d
        if isinstance(v, str):
            try:
                d = _dt.datetime.fromisoformat(v.replace("Z", "+00:00"))
                return d if d.tzinfo else d.replace(tzinfo=_dt.timezone.utc)
            except ValueError:
                pass
        raise ConditionTypeError(f"Wrong type: '{to_str(v)}' is not a valid date [condition {side}]")
    if typ == "array":
        if isinstance(v, list):
            return v
        if not strict and isinstance(v, str):
            import json

            try:
                p = json.loads(v)
                if isinstance(p, list):
                    return p
            except ValueError:
                pass
        raise ConditionTypeError(f"Wrong type: '{to_str(v)}' is a {type_name(v)} but was expecting an array [condition {side}]")
    if typ == "object":
        if isinstance(v, dict):
            return v
        raise ConditionTypeError(f"Wrong type: '{to_str(v)}' is a {type_name(v)} but was expecting an object [condition {side}]")
    return v


def _json(v: Any) -> str:
    from ..jsvalues import json_stringify

    return json_stringify(v)


def type_name(v: Any) -> str:
    if isinstance(v, bool):
        return "boolean"
    if is_num(v):
        return "number"
    if isinstance(v, str):
        return "string"
    if isinstance(v, list):
        return "array"
    if isinstance(v, dict):
        return "object"
    return "null"


_UNARY = {"exists", "notExists", "empty", "notEmpty", "true", "false"}


def _empty_number(v: Any, version: int) -> Any:
    """Filter version 3+ (IF 2.3, Filter 2.3, Switch 3.4): an empty string or array given to a
    number comparison is an empty value (null), not 0."""
    if version >= 3 and ((isinstance(v, str) and v.strip() == "") or (isinstance(v, list) and not v)):
        return None
    return v


def evaluate(left: Any, right: Any, typ: str, op: str, case_sensitive: bool, strict: bool, version: int = 1) -> bool:
    if typ == "number":
        left, right = _empty_number(left, version), _empty_number(right, version)
    if op == "exists":
        return left is not None and left is not U
    if op == "notExists":
        return left is None or left is U
    if op == "empty":
        return _is_empty(left)
    if op == "notEmpty":
        return not _is_empty(left)
    lv = _coerce(left, typ, strict, "left")
    if op in ("true", "false") and typ == "boolean":
        return lv is (op == "true")
    r = right if op in ("lengthEquals", "lengthNotEquals", "lengthGt", "lengthLt", "lengthGte", "lengthLte", "contains", "notContains") and typ in ("array", "object") else _coerce(right, typ, strict, "right")
    is_regex = op in ("regex", "notRegex")
    if typ == "string" and not case_sensitive:
        # n8n lowercases the left operand, and the right one unless it is a regex pattern.
        # Filter version 4+ (IF 2.4, Filter 2.4, Switch 3.5) instead keeps the left operand and
        # compiles the regex with the `i` flag, so `[A-Z]` still matches lowercase input.
        if isinstance(lv, str) and not (is_regex and version >= 4):
            lv = lv.lower()
        if isinstance(r, str) and not is_regex:
            r = r.lower()
    if typ == "string":
        # n8n compares strings as `left ?? ''` and `right ?? ''`.
        lv = "" if lv is None or lv is U else lv
        r = "" if r is None or r is U else r
    elif lv is None or lv is U:
        rn = None if r is U else r
        if op == "equals":
            return rn is None  # JS: null === right
        if op == "notEquals":
            return rn is not None
        if typ == "number" and is_num(rn) and op in ("gt", "gte", "lt", "lte"):
            lv = 0  # JS relational comparison converts null to 0
        else:
            return False
    if op == "equals":
        if typ == "dateTime":
            return lv == r
        if typ in ("array", "object"):
            return lv == r
        return lv == r and type(lv) is type(r) or (is_num(lv) and is_num(r) and lv == r)
    if op == "notEquals":
        return not evaluate(left, right, typ, "equals", case_sensitive, strict, version)
    if typ == "string":
        rs = r if isinstance(r, str) else ("" if r is None or r is U else to_str(r))
        if op == "contains":
            return rs in lv
        if op == "notContains":
            return rs not in lv
        if op == "startsWith":
            return lv.startswith(rs)
        if op == "notStartsWith":
            return not lv.startswith(rs)
        if op == "endsWith":
            return lv.endswith(rs)
        if op == "notEndsWith":
            return not lv.endswith(rs)
        if op in ("regex", "notRegex"):
            m = re.fullmatch(r"/(.*)/([a-z]*)", rs, re.S)
            pat, flags = (m.group(1), m.group(2)) if m else (rs, "")
            f = re.I if "i" in flags or (not case_sensitive and version >= 4) else 0
            hit = re.search(pat, lv, f) is not None
            return hit if op == "regex" else not hit
    if typ in ("number", "dateTime"):
        if r is None or r is U:
            return False
        if op == "gt":
            return lv > r
        if op == "gte":
            return lv >= r
        if op == "lt":
            return lv < r
        if op == "lte":
            return lv <= r
        if op == "after":
            return lv > r
        if op == "before":
            return lv < r
        if op == "afterOrEquals":
            return lv >= r
        if op == "beforeOrEquals":
            return lv <= r
    if typ == "array":
        n = to_num(right) if op.startswith("length") else None
        if op == "contains":
            return any(loose_eq(x, right) and type(x) is type(right) or x == right for x in lv)
        if op == "notContains":
            return not any(x == right for x in lv)
        if op == "lengthEquals":
            return len(lv) == n
        if op == "lengthNotEquals":
            return len(lv) != n
        if op == "lengthGt":
            return len(lv) > n
        if op == "lengthLt":
            return len(lv) < n
        if op == "lengthGte":
            return len(lv) >= n
        if op == "lengthLte":
            return len(lv) <= n
    raise Unsupported(f"condition operator {typ}.{op}")


def _options(ctx: NodeContext, cond: dict, node_opts: dict, item: Optional[Item], index: int) -> tuple[bool, bool, int]:
    opts = cond.get("options") or {}
    cs = ctx.resolve(opts.get("caseSensitive", True), item, index)
    tv = ctx.resolve(opts.get("typeValidation", "strict"), item, index)
    if truthy(ctx.resolve(node_opts.get("ignoreCase", False), item, index)):
        cs = False
    strict = tv != "loose" and not truthy(ctx.resolve(node_opts.get("looseTypeValidation", False), item, index))
    version = ctx.resolve(opts.get("version", 1), item, index)
    return bool(truthy(cs)), strict, int(to_num(version)) if is_num(to_num(version)) and to_num(version) == to_num(version) else 1


def filter_matches(ctx: NodeContext, cond: Any, item: Item, index: int, node_opts: Optional[dict] = None) -> bool:
    """Evaluate an n8n "filter" parameter value (`{conditions:[...], combinator, options}`) for one item."""
    if not isinstance(cond, dict):
        raise Unsupported("condition parameter shape")
    cs, strict, version = _options(ctx, cond, node_opts or {}, item, index)
    combinator = ctx.resolve(cond.get("combinator", "and"), item, index)
    results = []
    for c in cond.get("conditions") or []:
        operator = c.get("operator") or {}
        typ = operator.get("type", "string")
        op = operator.get("operation", "equals")
        left = ctx.resolve(c.get("leftValue", ""), item, index)
        right = U if operator.get("singleValue") or op in _UNARY else ctx.resolve(c.get("rightValue", ""), item, index)
        r = evaluate(left, right, typ, op, cs, strict, version)
        if combinator == "or" and r:
            return True
        if combinator != "or" and not r:
            return False
        results.append(r)
    # "and": every condition passed; "or": none passed (or there were none).
    return combinator != "or" or not results


def legacy_if_matches(ctx: NodeContext, params: dict, item: Item, index: int) -> bool:
    """IF v1: `conditions: {string: [...], number: [...], boolean: [...], dateTime: [...]}`."""
    conds = params.get("conditions") or {}
    combine = ctx.resolve(params.get("combineOperation", "all"), item, index)
    results: list[bool] = []
    for typ, rows in conds.items():
        for row in rows or []:
            v1 = ctx.resolve(row.get("value1", ""), item, index)
            v2 = ctx.resolve(row.get("value2", ""), item, index)
            op = row.get("operation", "equal" if typ != "string" else "equal")
            results.append(_legacy(typ, op, v1, v2))
    if not results:
        return combine == "all"
    return all(results) if combine == "all" else any(results)


def legacy_compare(typ: str, op: str, a: Any, b: Any) -> bool:
    """Comparison used by IF v1 and Switch v1 (n8n's pre-filter-component semantics)."""
    return _legacy(typ, op, a, b)


def _legacy(typ: str, op: str, a: Any, b: Any) -> bool:
    if op == "isEmpty":
        return _is_empty(a)
    if op == "isNotEmpty":
        return not _is_empty(a)
    if typ == "number":
        x, y = to_num(a), to_num(b)
        return {"equal": x == y, "notEqual": x != y, "larger": x > y, "largerEqual": x >= y, "smaller": x < y, "smallerEqual": x <= y}[op]
    if typ == "boolean":
        return {"equal": truthy(a) == truthy(b), "notEqual": truthy(a) != truthy(b)}[op]
    if typ == "dateTime" and op in ("after", "before"):
        x, y = _coerce(a, "dateTime", False, "value1"), _coerce(b, "dateTime", False, "value2")
        return x > y if op == "after" else x < y
    if typ == "string":
        s, t = to_str(a) if a is not U else "", to_str(b) if b is not U else ""
        ops = {"equal": s == t, "notEqual": s != t, "contains": t in s, "notContains": t not in s, "startsWith": s.startswith(t),
               "notStartsWith": not s.startswith(t), "endsWith": s.endswith(t), "notEndsWith": not s.endswith(t),
               "regex": re.search(t, s) is not None, "notRegex": re.search(t, s) is None}
        if op in ops:
            return ops[op]
    raise Unsupported(f"IF v1 condition {typ}.{op}")
