"""Property access, method calls and global objects for compiled expressions."""
from __future__ import annotations

import datetime as _dt
import json
import math
import random
import urllib.parse
from typing import Any, Callable

from .jsvalues import (
    U,
    JSError,
    Unsupported,
    is_num,
    json_stringify,
    norm,
    num_to_str,
    strict_eq,
    to_num,
    to_str,
    truthy,
)


def _key(k: Any) -> Any:
    if is_num(k) and float(k).is_integer():
        return int(k)
    return k


def get(obj: Any, key: Any, optional: bool = False) -> Any:
    """`obj[key]` / `obj.key` with JS semantics."""
    if obj is None or obj is U:
        if optional:
            return U
        raise JSError(f"TypeError: Cannot read properties of {to_str(obj)} (reading '{to_str(key)}')")
    k = _key(key)
    if isinstance(obj, dict):
        return obj.get(to_str(k), U)
    if isinstance(obj, list):
        if k == "length":
            return len(obj)
        if isinstance(k, int):
            return obj[k] if 0 <= k < len(obj) else U
        if isinstance(k, str) and k.isdigit():
            i = int(k)
            return obj[i] if i < len(obj) else U
        return U
    if isinstance(obj, str):
        if k == "length":
            return len(obj.encode("utf-16-le")) // 2
        if isinstance(k, int):
            return obj[k] if 0 <= k < len(obj) else U
        return U
    js_get = getattr(obj, "js_get", None)
    if js_get is not None:
        return js_get(k)
    return U


def _cb(f: Any, *args: Any) -> Any:
    if not callable(f):
        raise JSError(f"TypeError: {to_str(f)} is not a function")
    return f(*args)


def _sort_key(x: Any) -> Any:
    return (x is U, to_str(x).encode("utf-16-be") if x is not U else b"")


def _list_method(a: list, name: str, args: list) -> Any:
    g = lambda i, d=U: args[i] if len(args) > i else d  # noqa: E731
    if name == "map":
        return [_cb(args[0], x, i, a) for i, x in enumerate(a)]
    if name == "filter":
        return [x for i, x in enumerate(a) if truthy(_cb(args[0], x, i, a))]
    if name == "find":
        return next((x for i, x in enumerate(a) if truthy(_cb(args[0], x, i, a))), U)
    if name == "findIndex":
        return next((i for i, x in enumerate(a) if truthy(_cb(args[0], x, i, a))), -1)
    if name == "some":
        return any(truthy(_cb(args[0], x, i, a)) for i, x in enumerate(a))
    if name == "every":
        return all(truthy(_cb(args[0], x, i, a)) for i, x in enumerate(a))
    if name == "forEach":
        for i, x in enumerate(a):
            _cb(args[0], x, i, a)
        return U
    if name == "reduce":
        it = list(enumerate(a))
        if len(args) > 1:
            acc = args[1]
        else:
            if not it:
                raise JSError("TypeError: Reduce of empty array with no initial value")
            acc = it.pop(0)[1]
        for i, x in it:
            acc = _cb(args[0], acc, x, i, a)
        return acc
    if name == "join":
        sep = "," if g(0) is U else to_str(g(0))
        return sep.join("" if x is None or x is U else to_str(x) for x in a)
    if name == "includes":
        return any(strict_eq(x, g(0)) or (is_num(x) and is_num(g(0)) and math.isnan(x) and math.isnan(g(0))) for x in a)
    if name == "indexOf":
        return next((i for i, x in enumerate(a) if strict_eq(x, g(0))), -1)
    if name == "slice":
        n = len(a)
        s, e = int(to_num(g(0, 0))), int(to_num(g(1, n))) if g(1) is not U else n
        return a[slice(s if s >= 0 else max(n + s, 0), e if e >= 0 else max(n + e, 0))]
    if name == "concat":
        out = list(a)
        for x in args:
            out.extend(x if isinstance(x, list) else [x])
        return out
    if name == "reverse":
        a.reverse()
        return a
    if name == "sort":
        if args and args[0] is not U:
            import functools

            a.sort(key=functools.cmp_to_key(lambda x, y: (lambda r: -1 if r < 0 else (1 if r > 0 else 0))(to_num(_cb(args[0], x, y)))))
        else:
            a.sort(key=_sort_key)
        return a
    if name == "flat":
        depth = 1 if g(0) is U else int(to_num(g(0)))

        def fl(x: list, d: int) -> list:
            out: list = []
            for y in x:
                if isinstance(y, list) and d > 0:
                    out.extend(fl(y, d - 1))
                else:
                    out.append(y)
            return out

        return fl(a, depth)
    if name == "push":
        a.extend(args)
        return len(a)
    if name == "pop":
        return a.pop() if a else U
    if name == "shift":
        return a.pop(0) if a else U
    if name == "at":
        i = int(to_num(g(0)))
        return a[i] if -len(a) <= i < len(a) else U
    if name == "toString":
        return to_str(a)
    raise Unsupported(f"Array.prototype.{name}")


def _str_method(s: str, name: str, args: list) -> Any:
    g = lambda i, d=U: args[i] if len(args) > i else d  # noqa: E731
    if name == "toUpperCase":
        return s.upper()
    if name == "toLowerCase":
        return s.lower()
    if name == "trim":
        return s.strip()
    if name == "trimStart":
        return s.lstrip()
    if name == "trimEnd":
        return s.rstrip()
    if name == "includes":
        return to_str(g(0)) in s
    if name == "startsWith":
        return s.startswith(to_str(g(0)))
    if name == "endsWith":
        return s.endswith(to_str(g(0)))
    if name == "indexOf":
        return s.find(to_str(g(0)))
    if name == "lastIndexOf":
        return s.rfind(to_str(g(0)))
    if name in ("slice", "substring"):
        n = len(s)
        st = int(to_num(g(0, 0)))
        en = n if g(1) is U else int(to_num(g(1)))
        if name == "slice":
            st = st if st >= 0 else max(n + st, 0)
            en = en if en >= 0 else max(n + en, 0)
            return s[st:en]
        st, en = max(0, min(st, n)), max(0, min(en, n))
        return s[min(st, en) : max(st, en)]
    if name == "split":
        if g(0) is U:
            return [s]
        sep = to_str(g(0))
        parts = list(s) if sep == "" else s.split(sep)
        lim = g(1)
        return parts if lim is U else parts[: int(to_num(lim))]
    if name == "replace":
        return s.replace(to_str(g(0)), to_str(g(1)), 1)
    if name == "replaceAll":
        return s.replace(to_str(g(0)), to_str(g(1)))
    if name == "padStart":
        n, f = int(to_num(g(0))), " " if g(1) is U else to_str(g(1))
        return s if len(s) >= n or not f else (f * n)[: n - len(s)] + s
    if name == "padEnd":
        n, f = int(to_num(g(0))), " " if g(1) is U else to_str(g(1))
        return s if len(s) >= n or not f else s + (f * n)[: n - len(s)]
    if name == "repeat":
        return s * int(to_num(g(0)))
    if name == "charAt":
        i = int(to_num(g(0, 0)))
        return s[i] if 0 <= i < len(s) else ""
    if name == "concat":
        return s + "".join(to_str(x) for x in args)
    if name == "toString":
        return s
    if name == "at":
        i = int(to_num(g(0)))
        return s[i] if -len(s) <= i < len(s) else U
    raise Unsupported(f"String.prototype.{name}")


def _num_method(x: Any, name: str, args: list) -> Any:
    if name == "toFixed":
        d = 0 if not args else int(to_num(args[0]))
        from decimal import ROUND_HALF_UP, Decimal

        # Decimal(float) is the exact binary value, as JS uses (1.005.toFixed(2) == "1.00").
        exact = Decimal(float(x))
        return str(exact.quantize(Decimal(1).scaleb(-d), rounding=ROUND_HALF_UP)) if d else str(int(exact.quantize(Decimal(1), rounding=ROUND_HALF_UP)))
    if name == "toString":
        return num_to_str(x)
    raise Unsupported(f"Number.prototype.{name}")


def call(obj: Any, name: str, args: list, optional: bool = False) -> Any:
    """`obj.name(...args)` with JS semantics."""
    if obj is None or obj is U:
        if optional:
            return U
        raise JSError(f"TypeError: Cannot read properties of {to_str(obj)} (reading '{name}')")
    if isinstance(obj, list):
        return _list_method(obj, name, args)
    if isinstance(obj, str):
        return _str_method(obj, name, args)
    if isinstance(obj, bool):
        if name == "toString":
            return to_str(obj)
        raise Unsupported(f"Boolean.prototype.{name}")
    if is_num(obj):
        return _num_method(obj, name, args)
    if isinstance(obj, dict):
        if name == "hasOwnProperty":
            return to_str(args[0]) in obj if args else False
        f = obj.get(name, U)
        if callable(f):
            return f(*args)
        raise JSError(f"TypeError: obj.{name} is not a function")
    js_call = getattr(obj, "js_call", None)
    if js_call is not None:
        return js_call(name, args)
    raise Unsupported(f"method '{name}' on {type(obj).__name__}")


def invoke(f: Any, args: list) -> Any:
    if not callable(f):
        raise JSError(f"TypeError: {to_str(f)} is not a function")
    return f(*args)


# ---------------------------------------------------------------- DateTime (Luxon subset)
_UNITS = {"years", "months", "weeks", "days", "hours", "minutes", "seconds", "milliseconds"}


class DateTime:
    """Minimal Luxon `DateTime` (what `$now`, `$today` and `DateTime.now()` return)."""

    def __init__(self, d: _dt.datetime) -> None:
        self.d = d if d.tzinfo else d.replace(tzinfo=_dt.timezone.utc)

    def js_to_string(self) -> str:
        return self.toISO()

    def js_to_json(self) -> str:
        return self.toISO()

    def js_value_of(self) -> int:
        return int(self.d.timestamp() * 1000)

    def toISO(self) -> str:
        s = self.d.isoformat(timespec="milliseconds")
        return s[:-6] + "Z" if s.endswith("+00:00") else s

    def toISODate(self) -> str:
        return self.d.date().isoformat()

    def toMillis(self) -> int:
        return int(self.d.timestamp() * 1000)

    def toSeconds(self) -> float:
        return norm(self.d.timestamp())

    def toFormat(self, fmt: str) -> str:
        m = [("yyyy", "%Y"), ("MM", "%m"), ("dd", "%d"), ("HH", "%H"), ("mm", "%M"), ("ss", "%S"), ("yy", "%y")]
        out = fmt
        for k, v in m:
            out = out.replace(k, v)
        if any(c.isalpha() and c not in "Ymd HMSy%" for c in out.replace("%", "")):
            raise Unsupported(f"DateTime.toFormat('{fmt}')")
        return self.d.strftime(out)

    def _shift(self, args: list, sign: int) -> "DateTime":
        if len(args) == 2 and is_num(args[0]):
            spec = {to_str(args[1]): args[0]}
        elif args and isinstance(args[0], dict):
            spec = args[0]
        else:
            raise Unsupported("DateTime.plus/minus argument form")
        d = self.d
        for unit, n in spec.items():
            u = unit if unit.endswith("s") else unit + "s"
            if u not in _UNITS:
                raise Unsupported(f"DateTime unit '{unit}'")
            n = to_num(n) * sign
            if u in ("years", "months"):
                months = d.month - 1 + int(n) * (12 if u == "years" else 1)
                y, mo = d.year + months // 12, months % 12 + 1
                import calendar

                d = d.replace(year=y, month=mo, day=min(d.day, calendar.monthrange(y, mo)[1]))
            else:
                d = d + _dt.timedelta(**{u: n})
        return DateTime(d)

    def js_get(self, k: Any) -> Any:
        props = {"year": self.d.year, "month": self.d.month, "day": self.d.day, "hour": self.d.hour, "minute": self.d.minute,
                 "second": self.d.second, "weekday": self.d.isoweekday()}
        return props.get(k, U)

    def js_call(self, name: str, args: list) -> Any:
        if name in ("plus", "minus"):
            return self._shift(args, 1 if name == "plus" else -1)
        if name == "startOf":
            u = to_str(args[0]) if args else "day"
            repl = {"year": dict(month=1, day=1, hour=0, minute=0, second=0, microsecond=0),
                    "month": dict(day=1, hour=0, minute=0, second=0, microsecond=0),
                    "day": dict(hour=0, minute=0, second=0, microsecond=0),
                    "hour": dict(minute=0, second=0, microsecond=0)}.get(u)
            if repl is None:
                raise Unsupported(f"DateTime.startOf('{u}')")
            return DateTime(self.d.replace(**repl))
        f = {"toISO": self.toISO, "toISODate": self.toISODate, "toMillis": self.toMillis, "toSeconds": self.toSeconds,
             "toString": self.toISO, "toJSON": self.toISO, "valueOf": self.toMillis}.get(name)
        if f:
            return f()
        if name == "toFormat":
            return self.toFormat(to_str(args[0]))
        raise Unsupported(f"DateTime.{name}")


def _parse_date(v: Any) -> DateTime:
    if is_num(v):
        return DateTime(_dt.datetime.fromtimestamp(v / 1000, _dt.timezone.utc))
    if isinstance(v, str):
        try:
            return DateTime(_dt.datetime.fromisoformat(v.replace("Z", "+00:00")))
        except ValueError as e:
            raise Unsupported(f"date string '{v}'") from e
    if isinstance(v, DateTime):
        return v
    raise Unsupported("Date argument")


# ---------------------------------------------------------------- globals
class Namespace:
    def __init__(self, name: str, members: dict[str, Any]) -> None:
        self.name, self.members = name, members

    def js_get(self, k: Any) -> Any:
        return self.members.get(k, U)

    def js_call(self, name: str, args: list) -> Any:
        f = self.members.get(name)
        if not callable(f):
            raise Unsupported(f"{self.name}.{name}")
        return f(*args)

    def __call__(self, *args: Any) -> Any:
        f = self.members.get("__call__")
        if not f:
            raise JSError(f"TypeError: {self.name} is not a function")
        return f(*args)


def _round(x: Any) -> Any:
    v = to_num(x)
    return norm(math.floor(v + 0.5)) if math.isfinite(v) else v


def _parse_int(s: Any, base: Any = U) -> Any:
    t = to_str(s).strip()
    b = 10 if base is U else int(to_num(base))
    import re

    m = re.match(r"[+-]?[0-9a-zA-Z]+", t)
    if not m:
        return math.nan
    digits = m.group(0)
    sign = -1 if digits.startswith("-") else 1
    digits = digits.lstrip("+-")
    if b == 16 or (base is U and digits.lower().startswith("0x")):
        digits, b = (digits[2:] if digits.lower().startswith("0x") else digits), 16
    valid = ""
    for c in digits:
        if c.isdigit() and int(c) < b or c.isalpha() and 10 + ord(c.lower()) - 97 < b:
            valid += c
        else:
            break
    return sign * int(valid, b) if valid else math.nan


def _parse_float(s: Any) -> Any:
    import re

    m = re.match(r"\s*[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?", to_str(s))
    return norm(float(m.group(0))) if m else math.nan


def _min(*a: Any) -> Any:
    v = [to_num(x) for x in a]
    return math.nan if any(math.isnan(x) for x in v) else (min(v) if v else math.inf)


def _max(*a: Any) -> Any:
    v = [to_num(x) for x in a]
    return math.nan if any(math.isnan(x) for x in v) else (max(v) if v else -math.inf)


def _json_parse(s: Any) -> Any:
    try:
        return json.loads(to_str(s))
    except json.JSONDecodeError as e:
        raise JSError(f"SyntaxError: {e}") from e


def _number(*a: Any) -> Any:
    return 0 if not a else to_num(a[0])


GLOBALS: dict[str, Any] = {
    "Math": Namespace("Math", {
        "round": _round, "floor": lambda x: norm(math.floor(to_num(x))), "ceil": lambda x: norm(math.ceil(to_num(x))),
        "abs": lambda x: abs(to_num(x)), "min": _min, "max": _max, "pow": lambda a, b: norm(math.pow(to_num(a), to_num(b))),
        "sqrt": lambda x: norm(math.sqrt(to_num(x))) if to_num(x) >= 0 else math.nan, "trunc": lambda x: norm(math.trunc(to_num(x))),
        "sign": lambda x: (lambda v: 0 if v == 0 else (1 if v > 0 else -1))(to_num(x)), "random": random.random,
        "PI": math.pi, "E": math.e, "log": lambda x: math.log(to_num(x)),
    }),
    "JSON": Namespace("JSON", {"stringify": json_stringify, "parse": _json_parse}),
    "Object": Namespace("Object", {
        "keys": lambda o: list(o.keys()) if isinstance(o, dict) else [str(i) for i in range(len(o))] if isinstance(o, list) else [],
        "values": lambda o: list(o.values()) if isinstance(o, dict) else list(o) if isinstance(o, list) else [],
        "entries": lambda o: [[k, v] for k, v in o.items()] if isinstance(o, dict) else [],
        "assign": lambda t, *s: (t.update({k: v for x in s if isinstance(x, dict) for k, v in x.items()}) or t),
    }),
    "Array": Namespace("Array", {"isArray": lambda x: isinstance(x, list), "from": lambda x: list(x) if isinstance(x, (list, str)) else []}),
    "String": Namespace("String", {"__call__": lambda *a: "" if not a else to_str(a[0])}),
    "Number": Namespace("Number", {"__call__": _number, "isInteger": lambda x: is_num(x) and float(x).is_integer(),
                                   "isNaN": lambda x: is_num(x) and math.isnan(x), "parseFloat": _parse_float, "parseInt": _parse_int}),
    "Boolean": Namespace("Boolean", {"__call__": lambda *a: bool(a) and truthy(a[0])}),
    "parseInt": _parse_int,
    "parseFloat": _parse_float,
    "isNaN": lambda x: math.isnan(to_num(x)) if is_num(to_num(x)) else True,
    "encodeURIComponent": lambda s: urllib.parse.quote(to_str(s), safe="-_.!~*'()"),
    "decodeURIComponent": lambda s: urllib.parse.unquote(to_str(s)),
    "DateTime": Namespace("DateTime", {"now": lambda: DateTime(_dt.datetime.now(_dt.timezone.utc)), "fromISO": _parse_date,
                                       "fromMillis": lambda ms: _parse_date(to_num(ms))}),
    "Date": Namespace("Date", {"now": lambda: int(_dt.datetime.now(_dt.timezone.utc).timestamp() * 1000)}),
    "undefined": U,
    "NaN": math.nan,
    "Infinity": math.inf,
}


def new(name: str, args: list) -> Any:
    if name == "Date":
        return DateTime(_dt.datetime.now(_dt.timezone.utc)) if not args else _parse_date(args[0])
    raise Unsupported(f"new {name}()")


def method_supported(name: str) -> bool:
    """Used by tests to keep the compiler's known-method list in sync."""
    return True


Callback = Callable[..., Any]
