"""JavaScript value semantics used by compiled n8n expressions.

n8n expressions are JavaScript. The compiler translates them into calls to these helpers so
that truthiness, `+`, comparisons, `undefined`, property access and method calls behave as
they do in n8n rather than as in Python.
"""
from __future__ import annotations

import json
import math
import re
from typing import Any, Callable


class _Undefined:
    __slots__ = ()

    def __repr__(self) -> str:
        return "undefined"

    def __bool__(self) -> bool:
        return False


U = _Undefined()


class JSError(Exception):
    """A JavaScript runtime error (TypeError, ReferenceError, ...) raised by an expression."""


class Unsupported(JSError):
    """A JavaScript feature the n8n2py runtime does not implement. Never silently ignored."""


def is_num(v: Any) -> bool:
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def is_primitive(v: Any) -> bool:
    return v is None or v is U or isinstance(v, (bool, int, float, str))


# ---------------------------------------------------------------- conversions
def truthy(v: Any) -> bool:
    if v is None or v is U:
        return False
    if isinstance(v, bool):
        return v
    if is_num(v):
        return v != 0 and not math.isnan(v)
    if isinstance(v, str):
        return len(v) > 0
    return True


def num_to_str(x: float) -> str:
    if isinstance(x, int):
        return str(x)
    if math.isnan(x):
        return "NaN"
    if math.isinf(x):
        return "Infinity" if x > 0 else "-Infinity"
    if x == 0:
        return "0"
    if x.is_integer() and abs(x) < 2**53:
        return str(int(x))
    if x.is_integer() and abs(x) < 1e21:
        # Shortest round-trip digits, then zeros (JS prints 123456789012345680000).
        mant, exp = repr(x).split("e") if "e" in repr(x) else (repr(x).rstrip("0").rstrip("."), "0")
        digits = mant.replace(".", "").replace("-", "")
        frac = len(mant.split(".")[1]) if "." in mant else 0
        return ("-" if x < 0 else "") + digits + "0" * (int(exp) - frac)
    r = repr(x)
    if "e" in r:
        mant, exp = r.split("e")
        sign = "-" if exp.startswith("-") else "+"
        exp = exp.lstrip("+-").lstrip("0") or "0"
        if abs(x) >= 1e21 or abs(x) < 1e-6:
            return f"{mant}e{sign}{exp}"
        return format(x, "f").rstrip("0").rstrip(".")
    return r


def to_str(v: Any) -> str:
    if v is None:
        return "null"
    if v is U:
        return "undefined"
    if isinstance(v, bool):
        return "true" if v else "false"
    if is_num(v):
        return num_to_str(v)
    if isinstance(v, str):
        return v
    if isinstance(v, list):
        return ",".join("" if x is None or x is U else to_str(x) for x in v)
    if isinstance(v, dict):
        return "[object Object]"
    js = getattr(v, "js_to_string", None)
    if js:
        return js()
    return str(v)


def to_num(v: Any) -> float:
    if v is None:
        return 0
    if v is U:
        return math.nan
    if isinstance(v, bool):
        return 1 if v else 0
    if is_num(v):
        return v
    if isinstance(v, str):
        s = v.strip()
        if s == "":
            return 0
        try:
            if s.lower().startswith(("0x", "-0x", "+0x")):
                return float(int(s, 16)) if not s.startswith(("-", "+")) else math.nan
            if s in ("Infinity", "+Infinity"):
                return math.inf
            if s == "-Infinity":
                return -math.inf
            if not re.fullmatch(r"[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?", s):
                return math.nan
            f = float(s)
            return int(f) if f.is_integer() and abs(f) < 2**53 else f
        except ValueError:
            return math.nan
    if isinstance(v, list):
        if len(v) == 0:
            return 0
        if len(v) == 1:
            return to_num(to_str(v[0]))
        return math.nan
    ms = getattr(v, "js_value_of", None)
    if ms:
        return ms()
    return math.nan


def norm(x: float) -> float:
    """Keep integral results as int so JSON output matches n8n (1 not 1.0)."""
    if isinstance(x, float) and x.is_integer() and abs(x) < 2**53:
        return int(x)
    return x


def typeof(v: Any) -> str:
    if v is U:
        return "undefined"
    if v is None:
        return "object"
    if isinstance(v, bool):
        return "boolean"
    if is_num(v):
        return "number"
    if isinstance(v, str):
        return "string"
    if callable(v):
        return "function"
    return "object"


def to_primitive(v: Any) -> Any:
    if is_primitive(v):
        return v
    if isinstance(v, (list, dict)):
        return to_str(v)
    vo = getattr(v, "js_value_of", None)
    if vo:
        return to_str(v)
    return to_str(v)


# ---------------------------------------------------------------- operators
def add(a: Any, b: Any) -> Any:
    a, b = to_primitive(a), to_primitive(b)
    if isinstance(a, str) or isinstance(b, str):
        return to_str(a) + to_str(b)
    return norm(to_num(a) + to_num(b))


def sub(a: Any, b: Any) -> Any:
    return norm(to_num(a) - to_num(b))


def mul(a: Any, b: Any) -> Any:
    return norm(to_num(a) * to_num(b))


def div(a: Any, b: Any) -> Any:
    x, y = to_num(a), to_num(b)
    if y == 0:
        if x == 0 or math.isnan(x):
            return math.nan
        return math.inf if (x > 0) == (math.copysign(1, y) > 0) else -math.inf
    return norm(x / y)


def mod(a: Any, b: Any) -> Any:
    x, y = to_num(a), to_num(b)
    if y == 0 or math.isinf(x) or math.isnan(x) or math.isnan(y):
        return math.nan
    return norm(math.fmod(x, y))


def pow_(a: Any, b: Any) -> Any:
    try:
        return norm(math.pow(to_num(a), to_num(b)))
    except (OverflowError, ValueError):
        return math.nan


def neg(a: Any) -> Any:
    return norm(-to_num(a))


def strict_eq(a: Any, b: Any) -> bool:
    if is_num(a) and is_num(b):
        return a == b
    if type(a) is not type(b):
        return False
    if is_primitive(a):
        return a == b
    return a is b


def loose_eq(a: Any, b: Any) -> bool:
    if (a is None or a is U) and (b is None or b is U):
        return True
    if a is None or a is U or b is None or b is U:
        return False
    if is_primitive(a) and is_primitive(b):
        if type(a) is type(b) or (is_num(a) and is_num(b)):
            return strict_eq(a, b)
        return to_num(a) == to_num(b)
    if is_primitive(a) != is_primitive(b):
        return loose_eq(to_primitive(a), to_primitive(b))
    return a is b


def _cmp(a: Any, b: Any, op: Callable[[Any, Any], bool]) -> bool:
    a, b = to_primitive(a), to_primitive(b)
    if isinstance(a, str) and isinstance(b, str):
        return op(a.encode("utf-16-be"), b.encode("utf-16-be"))
    x, y = to_num(a), to_num(b)
    if math.isnan(x) or math.isnan(y):
        return False
    return op(x, y)


def lt(a: Any, b: Any) -> bool:
    return _cmp(a, b, lambda x, y: x < y)


def gt(a: Any, b: Any) -> bool:
    return _cmp(a, b, lambda x, y: x > y)


def le(a: Any, b: Any) -> bool:
    return _cmp(a, b, lambda x, y: x <= y)


def ge(a: Any, b: Any) -> bool:
    return _cmp(a, b, lambda x, y: x >= y)


def and_(a: Any, b: Callable[[], Any]) -> Any:
    return b() if truthy(a) else a


def or_(a: Any, b: Callable[[], Any]) -> Any:
    return a if truthy(a) else b()


def nullish(a: Any, b: Callable[[], Any]) -> Any:
    return b() if a is None or a is U else a


# ---------------------------------------------------------------- literals
class Spread:
    __slots__ = ("value",)

    def __init__(self, value: Any) -> None:
        self.value = value


def arr(items: list[Any]) -> list[Any]:
    out: list[Any] = []
    for x in items:
        if isinstance(x, Spread):
            v = x.value
            if isinstance(v, str):
                out.extend(list(v))
            elif isinstance(v, list):
                out.extend(v)
            elif hasattr(v, "js_iter"):
                out.extend(v.js_iter())
            else:
                raise JSError(f"TypeError: {to_str(v)} is not iterable")
        else:
            out.append(x)
    return out


def obj(pairs: list[tuple[Any, Any]]) -> dict[str, Any]:
    out: dict[str, Any] = {}
    for k, v in pairs:
        if isinstance(k, Spread):
            if isinstance(k.value, dict):
                out.update(k.value)
            elif isinstance(k.value, list):
                out.update({str(i): x for i, x in enumerate(k.value)})
        elif v is not U:
            out[to_str(k)] = v
        else:
            out[to_str(k)] = U
    return out


def tpl(parts: list[Any]) -> str:
    """JS template literal: every substitution goes through String()."""
    return "".join(p if isinstance(p, str) else to_str(p) for p in parts)


def to_json_value(v: Any) -> Any:
    """Convert a JS value to what n8n would store in item JSON (drops undefined, NaN → null)."""
    if v is U:
        return None
    if isinstance(v, float) and (math.isnan(v) or math.isinf(v)):
        return None
    if isinstance(v, dict):
        return {k: to_json_value(x) for k, x in v.items() if x is not U}
    if isinstance(v, list):
        return [to_json_value(x) for x in v]
    tj = getattr(v, "js_to_json", None)
    if tj:
        return tj()
    return v


def json_stringify(v: Any, replacer: Any = None, indent: Any = None) -> Any:
    if v is U or callable(v):
        return U
    ind = None
    if is_num(indent) and indent > 0:
        ind = min(int(indent), 10)
    elif isinstance(indent, str) and indent:
        ind = indent[:10]
    return json.dumps(
        to_json_value(v),
        ensure_ascii=False,
        separators=(",", ":") if ind is None else (",", ": "),
        indent=ind,
        default=lambda o: to_str(o),
    )


def n8n_template(parts: list[Any]) -> str:
    """Text with {{ }} substitutions: objects/arrays are rendered as JSON (n8n behaviour)."""
    out = []
    for p in parts:
        if isinstance(p, str):
            out.append(p)
        elif isinstance(p, (dict, list)):
            out.append(json_stringify(p))
        elif p is U or p is None:
            out.append("")
        else:
            out.append(to_str(p))
    return "".join(out)


def ref_error(name: str) -> Any:
    raise JSError(f"ReferenceError: {name} is not defined")


def unsupported(what: str) -> Any:
    raise Unsupported(f"{what} is not supported by the n8n2py runtime")


def nullish_p(v: Any) -> bool:
    return v is None or v is U


def void(_: Any) -> Any:
    return U


# ---------------------------------------------------------------- Code-node statements
class JSThrow(JSError):
    """A value thrown by JavaScript `throw`. The message is what n8n shows for the node."""

    def __init__(self, value: Any) -> None:
        self.value = value
        msg = getattr(value, "message", None)
        super().__init__(msg if isinstance(msg, str) else to_str(value))


def throw_(v: Any) -> JSThrow:
    return JSThrow(v)


def caught(e: BaseException) -> Any:
    """The JS value a `catch (e)` clause binds. Unsupported features are never swallowed."""
    if isinstance(e, Unsupported):
        raise e
    if isinstance(e, JSThrow):
        return e.value
    from .jsbuiltins import JSErrorObj

    msg = str(e)
    for kind in ("TypeError", "RangeError", "SyntaxError", "ReferenceError"):
        if msg.startswith(kind + ": "):
            return JSErrorObj(msg[len(kind) + 2 :], kind)
    return JSErrorObj(msg, "Error")


async def await_(v: Any) -> Any:
    import inspect

    while inspect.isawaitable(v):
        v = await v
    res = getattr(v, "js_settled", None)
    if res is not None:
        return await await_(res())
    return v


def inc(v: Any) -> Any:
    return norm(to_num(v) + 1)


def dec(v: Any) -> Any:
    return norm(to_num(v) - 1)


def first(*a: Any) -> Any:
    return a[0]


def last(*a: Any) -> Any:
    return a[-1] if a else U


def to_int32(v: Any) -> int:
    n = to_num(v)
    if not is_num(n) or math.isnan(n) or math.isinf(n):
        return 0
    n = int(n) & 0xFFFFFFFF
    return n - 0x100000000 if n >= 0x80000000 else n


def to_uint32(v: Any) -> int:
    return to_int32(v) & 0xFFFFFFFF


def bitand(a: Any, b: Any) -> int:
    return to_int32(to_int32(a) & to_int32(b))


def bitor(a: Any, b: Any) -> int:
    return to_int32(to_int32(a) | to_int32(b))


def bitxor(a: Any, b: Any) -> int:
    return to_int32(to_int32(a) ^ to_int32(b))


def bitnot(a: Any) -> int:
    return to_int32(~to_int32(a))


def shl(a: Any, b: Any) -> int:
    return to_int32(to_int32(a) << (to_uint32(b) & 31))


def shr(a: Any, b: Any) -> int:
    return to_int32(a) >> (to_uint32(b) & 31)


def ushr(a: Any, b: Any) -> int:
    return to_uint32(a) >> (to_uint32(b) & 31)


def prop_key(v: Any) -> str:
    return to_str(v)
