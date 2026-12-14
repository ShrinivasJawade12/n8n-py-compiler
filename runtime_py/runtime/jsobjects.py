"""Property access, method calls and global objects for compiled expressions."""
from __future__ import annotations

import datetime as _dt
import json
import math
import random
import urllib.parse
from typing import Any, Callable

from . import jsbuiltins as B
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
        props = getattr(obj, "js_props", None)
        if props is not None and k in props:
            return props[k]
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
    if is_num(obj) and not isinstance(obj, bool) and k in _NUM_METHODS:
        return lambda *a: _num_method(obj, k, list(a))
    return U


_WS = "\t\n\x0b\x0c\r \u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000\ufeff"
_MAXI = 2**53


def _ti(v: Any) -> int:
    """ToIntegerOrInfinity, with infinities clamped so Python slicing still works."""
    n = to_num(v)
    if not is_num(n) or math.isnan(n):
        return 0
    if math.isinf(n):
        return _MAXI if n > 0 else -_MAXI
    return max(-_MAXI, min(_MAXI, int(n)))


def _rel(v: Any, n: int, default: int) -> int:
    """A relative index (negative counts from the end), clamped to [0, n]."""
    if v is U:
        return default
    i = _ti(v)
    return max(n + i, 0) if i < 0 else min(i, n)


def _arity(f: Any) -> int | None:
    """How many positional arguments a native callback accepts (None = any number)."""
    import inspect

    try:
        sig = inspect.signature(f)
    except (TypeError, ValueError):
        return None
    n = 0
    for p in sig.parameters.values():
        if p.kind == p.VAR_POSITIONAL:
            return None
        if p.kind in (p.POSITIONAL_ONLY, p.POSITIONAL_OR_KEYWORD):
            n += 1
    return n


def apply_js(f: Any, args: tuple | list) -> Any:
    """Call `f` like JavaScript does: extra arguments are dropped, missing ones are undefined."""
    if not callable(f):
        raise JSError(f"TypeError: {to_str(f)} is not a function")
    n = _arity(f)
    return f(*args) if n is None or n >= len(args) else f(*args[:n])


def _cb(f: Any, *args: Any) -> Any:
    return apply_js(f, args)


def own_keys(d: dict) -> list:
    """JS own-property order: integer-like keys ascending, then the rest in insertion order."""
    ints = sorted((k for k in d if k.isdigit() and (k == "0" or not k.startswith("0")) and int(k) < 2**32 - 1), key=int)
    if not ints:
        return list(d.keys())
    s = frozenset(ints)
    return ints + [k for k in d if k not in s]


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
        st = _rel(g(1), len(a), 0)
        return any(strict_eq(x, g(0)) or (is_num(x) and is_num(g(0)) and math.isnan(x) and math.isnan(g(0))) for x in a[st:])
    if name == "indexOf":
        st = _rel(g(1), len(a), 0)
        return next((i for i in range(st, len(a)) if strict_eq(a[i], g(0))), -1)
    if name == "slice":
        n = len(a)
        s, e = _ti(g(0, 0)), _ti(g(1, n)) if g(1) is not U else n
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
        depth = 1 if g(0) is U else _ti(g(0))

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
    if name == "unshift":
        a[0:0] = args
        return len(a)
    if name == "splice":
        n = len(a)
        st = _ti(g(0, 0))
        st = max(n + st, 0) if st < 0 else min(st, n)
        cnt = n - st if g(1) is U else max(0, min(_ti(g(1)), n - st))
        removed = a[st : st + cnt]
        a[st : st + cnt] = args[2:]
        return removed
    if name == "lastIndexOf":
        top = len(a) - 1 if g(1) is U else (_ti(g(1)) if _ti(g(1)) >= 0 else len(a) + _ti(g(1)))
        return next((i for i in range(min(top, len(a) - 1), -1, -1) if strict_eq(a[i], g(0))), -1)
    if name in ("findLast", "findLastIndex"):
        for i in range(len(a) - 1, -1, -1):
            if truthy(_cb(args[0], a[i], i, a)):
                return a[i] if name == "findLast" else i
        return U if name == "findLast" else -1
    if name == "flatMap":
        out: list = []
        for i, x in enumerate(a):
            r = _cb(args[0], x, i, a)
            out.extend(r) if isinstance(r, list) else out.append(r)
        return out
    if name == "fill":
        n = len(a)
        st = _ti(g(1, 0))
        en = n if g(2) is U else _ti(g(2))
        st = max(n + st, 0) if st < 0 else min(st, n)
        en = max(n + en, 0) if en < 0 else min(en, n)
        for i in range(st, en):
            a[i] = g(0)
        return a
    if name == "reduceRight":
        it = list(enumerate(a))[::-1]
        if len(args) > 1:
            acc = args[1]
        else:
            if not it:
                raise JSError("TypeError: Reduce of empty array with no initial value")
            acc = it.pop(0)[1]
        for i, x in it:
            acc = _cb(args[0], acc, x, i, a)
        return acc
    if name == "keys":
        return list(range(len(a)))
    if name == "values":
        return list(a)
    if name == "entries":
        return [[i, x] for i, x in enumerate(a)]
    if name in ("toSorted", "toReversed"):
        return _list_method(list(a), "sort" if name == "toSorted" else "reverse", args)
    if name == "pop":
        return a.pop() if a else U
    if name == "shift":
        return a.pop(0) if a else U
    if name == "at":
        i = _ti(g(0))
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
        return s.strip(_WS)
    if name in ("trimStart", "trimLeft"):
        return s.lstrip(_WS)
    if name in ("trimEnd", "trimRight"):
        return s.rstrip(_WS)
    if name == "includes":
        if isinstance(g(0), B.JSRegExp):
            raise JSError("TypeError: First argument to String.prototype.includes must not be a regular expression")
        return s.find(to_str(g(0)), max(0, min(_ti(g(1)), len(s)))) != -1
    if name == "startsWith":
        return s.startswith(to_str(g(0)), max(0, min(_ti(g(1)), len(s))))
    if name == "endsWith":
        end = len(s) if g(1) is U else max(0, min(_ti(g(1)), len(s)))
        return s[:end].endswith(to_str(g(0)))
    if name == "indexOf":
        sub_, st = to_str(g(0)), max(0, min(_ti(g(1)), len(s)))
        return s.find(sub_, st)
    if name == "lastIndexOf":
        sub_ = to_str(g(0))
        n = to_num(g(1))
        top = len(s) if g(1) is U or not is_num(n) or math.isnan(n) else max(0, _ti(n))
        return s.rfind(sub_, 0, min(top, len(s)) + len(sub_))
    if name in ("slice", "substring"):
        n = len(s)
        st = _ti(g(0, 0))
        en = n if g(1) is U else _ti(g(1))
        if name == "slice":
            st = st if st >= 0 else max(n + st, 0)
            en = en if en >= 0 else max(n + en, 0)
            return s[st:en]
        st, en = max(0, min(st, n)), max(0, min(en, n))
        return s[min(st, en) : max(st, en)]
    if name == "split":
        return B.str_split(s, g(0), g(1))
    if name in ("replace", "replaceAll"):
        return B.str_replace(s, g(0), g(1), name == "replaceAll")
    if name == "match":
        return B.str_match(s, g(0))
    if name == "matchAll":
        return B.str_match_all(s, g(0))
    if name == "search":
        return B.str_search(s, g(0))
    if name == "charCodeAt":
        i = _ti(g(0, 0))
        u = s.encode("utf-16-le")
        return int.from_bytes(u[2 * i : 2 * i + 2], "little") if 0 <= i < len(u) // 2 else math.nan
    if name == "codePointAt":
        i = _ti(g(0, 0))
        return ord(s[i]) if 0 <= i < len(s) else U
    if name == "localeCompare":
        ka, kb = _collate(s), _collate(to_str(g(0)))
        return -1 if ka < kb else (1 if ka > kb else 0)
    if name == "normalize":
        import unicodedata

        return unicodedata.normalize("NFC" if g(0) is U else to_str(g(0)), s)
    if name in ("toLocaleUpperCase", "toLocaleLowerCase"):
        return s.upper() if "Upper" in name else s.lower()
    if name == "substr":
        n = len(s)
        st = _ti(g(0, 0))
        st = st if st >= 0 else max(n + st, 0)
        ln = n - st if g(1) is U else _ti(g(1))
        return s[st : st + max(ln, 0)]
    if name == "padStart":
        n, f = _ti(g(0)), " " if g(1) is U else to_str(g(1))
        return s if len(s) >= n or not f else (f * n)[: n - len(s)] + s
    if name == "padEnd":
        n, f = _ti(g(0)), " " if g(1) is U else to_str(g(1))
        return s if len(s) >= n or not f else s + (f * n)[: n - len(s)]
    if name == "repeat":
        c = to_num(g(0, 0))
        if is_num(c) and (c < 0 or math.isinf(c)):
            raise JSError("RangeError: Invalid count value: " + to_str(c))
        return s * _ti(c)
    if name == "charAt":
        i = _ti(g(0, 0))
        return s[i] if 0 <= i < len(s) else ""
    if name == "concat":
        return s + "".join(to_str(x) for x in args)
    if name == "toString":
        return s
    if name == "at":
        i = _ti(g(0))
        return s[i] if -len(s) <= i < len(s) else U
    raise Unsupported(f"String.prototype.{name}")


def _collate(s: str) -> tuple:
    """Approximation of ICU root collation (what Node's localeCompare uses): letters compare
    case- and accent-insensitively first; ties put lowercase before uppercase."""
    import unicodedata

    base = "".join(c for c in unicodedata.normalize("NFD", s) if not unicodedata.combining(c)).casefold()
    return (base, tuple(c.isupper() for c in s), s)


def _radix(x: float, r: int) -> str:
    if r == 10:
        return num_to_str(x)
    if math.isnan(x):
        return "NaN"
    if math.isinf(x):
        return "Infinity" if x > 0 else "-Infinity"
    digits = "0123456789abcdefghijklmnopqrstuvwxyz"
    neg, x = x < 0, abs(x)
    ip, fp = int(x), x - int(x)
    out = ""
    while True:
        out = digits[ip % r] + out
        ip //= r
        if not ip:
            break
    if fp:
        out += "."
        for _ in range(52):
            fp *= r
            d = int(fp)
            out += digits[d]
            fp -= d
            if not fp:
                break
    return ("-" if neg else "") + out


def _to_precision(x: float, p: int) -> str:
    if math.isnan(x) or math.isinf(x):
        return num_to_str(x)
    if not 1 <= p <= 100:
        raise JSError("RangeError: toPrecision() argument must be between 1 and 100")
    from decimal import ROUND_HALF_UP, Decimal

    if x == 0:
        return "0" if p == 1 else "0." + "0" * (p - 1)
    d = Decimal(float(x))
    e = d.adjusted()
    q = d.quantize(Decimal(1).scaleb(e - p + 1), rounding=ROUND_HALF_UP)
    if q.adjusted() != e:
        e = q.adjusted()
        q = d.quantize(Decimal(1).scaleb(e - p + 1), rounding=ROUND_HALF_UP)
    if e < -6 or e >= p:
        digits = str(abs(q.scaleb(-e))).replace(".", "")
        digits = (digits + "0" * p)[:p]
        m = digits[0] + ("." + digits[1:] if p > 1 else "")
        return ("-" if x < 0 else "") + f"{m}e{'+' if e >= 0 else '-'}{abs(e)}"
    return format(q, "f")


_NUM_METHODS = ("toFixed", "toString", "toPrecision", "valueOf", "toLocaleString")


def _num_method(x: Any, name: str, args: list) -> Any:
    if name == "toFixed":
        d = 0 if not args else _ti(args[0])
        if not 0 <= d <= 100:
            raise JSError("RangeError: toFixed() digits argument must be between 0 and 100")
        if math.isnan(x) or math.isinf(x) or abs(x) >= 1e21:
            return num_to_str(x)
        from decimal import ROUND_HALF_UP, Decimal

        # Decimal(float) is the exact binary value, as JS uses (1.005.toFixed(2) == "1.00").
        exact = Decimal(float(x))
        return str(exact.quantize(Decimal(1).scaleb(-d), rounding=ROUND_HALF_UP)) if d else str(int(exact.quantize(Decimal(1), rounding=ROUND_HALF_UP)))
    if name == "toString":
        r = 10 if not args or args[0] is U else _ti(args[0])
        if not 2 <= r <= 36:
            raise JSError("RangeError: toString() radix must be between 2 and 36")
        return _radix(x, r)
    if name == "toPrecision":
        return num_to_str(x) if not args or args[0] is U else _to_precision(x, _ti(args[0]))
    if name == "valueOf":
        return x
    raise Unsupported(f"Number.prototype.{name}")


def call(obj: Any, name: Any, args: list, optional: bool = False) -> Any:
    """`obj.name(...args)` with JS semantics."""
    if not isinstance(name, str):
        name = to_str(name)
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
        if name == "hasOwnProperty" and "hasOwnProperty" not in obj:
            return to_str(args[0]) in obj if args else False
        if name == "toString" and "toString" not in obj:
            return "[object Object]"
        f = obj.get(name, U)
        if callable(f):
            return f(*args)
        raise JSError(f"TypeError: obj.{name} is not a function")
    js_call = getattr(obj, "js_call", None)
    if js_call is not None:
        return js_call(name, args)
    raise Unsupported(f"method '{name}' on {type(obj).__name__}")


def invoke(f: Any, args: list) -> Any:
    return apply_js(f, args)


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
    if not math.isfinite(v):
        return v
    f = math.floor(v)
    return norm(f + 1 if v - f >= 0.5 else f)


def _parse_int(s: Any, base: Any = U) -> Any:
    t = to_str(s).strip()
    b = 0 if base is U else _ti(base)
    if b == 0:
        b = 10 if not t.lower().lstrip("+-").startswith("0x") else 16
    elif not 2 <= b <= 36:
        return math.nan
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
        "keys": lambda o: own_keys(o) if isinstance(o, dict) else [str(i) for i in range(len(o))] if isinstance(o, (list, str)) else [],
        "values": lambda o: [o[k] for k in own_keys(o)] if isinstance(o, dict) else list(o) if isinstance(o, (list, str)) else [],
        "entries": lambda o: [[k, o[k]] for k in own_keys(o)] if isinstance(o, dict) else [[str(i), v] for i, v in enumerate(o)] if isinstance(o, (list, str)) else [],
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


def _from_entries(entries: Any) -> dict:
    out: dict = {}
    for e in B.iter_js(entries):
        out[to_str(get(e, 0))] = get(e, 1)
    return out


def _array_from(x: Any, fn: Any = U, *_: Any) -> list:
    if isinstance(x, dict):
        n = _ti(x.get("length", 0)) if x.get("length", U) is not U else 0
        items: list = [x.get(str(i), U) for i in range(n)]
    elif x is None or x is U:
        raise JSError("TypeError: undefined is not iterable")
    elif isinstance(x, (list, str)) or hasattr(x, "js_iter"):
        items = list(B.iter_js(x))
    else:
        items = []
    return [fn(v, i) for i, v in enumerate(items)] if callable(fn) else items


def _err_ctor(name: str) -> Namespace:
    return Namespace(name, {"__call__": lambda *a: new(name, list(a))})


def _if(cond: Any, a: Any, b: Any = U) -> Any:
    return a if truthy(cond) else b


def _if_empty(v: Any, d: Any) -> Any:
    empty = v is None or v is U or v == "" or (isinstance(v, (list, dict)) and not v)
    return d if empty else v


GLOBALS["Object"].members.update({
    "fromEntries": _from_entries, "freeze": lambda o, *_: o, "getOwnPropertyNames": GLOBALS["Object"].members["keys"],
})
GLOBALS["Array"].members.update({"from": _array_from, "of": lambda *a: list(a)})
GLOBALS["Math"].members.update({
    "log10": lambda x: math.log10(to_num(x)) if to_num(x) > 0 else math.nan,
    "log2": lambda x: math.log2(to_num(x)) if to_num(x) > 0 else math.nan,
    "exp": lambda x: math.exp(to_num(x)), "cbrt": lambda x: norm(math.copysign(abs(to_num(x)) ** (1 / 3), to_num(x))),
    "hypot": lambda *a: norm(math.hypot(*(to_num(x) for x in a))), "sin": lambda x: math.sin(to_num(x)),
    "cos": lambda x: math.cos(to_num(x)), "tan": lambda x: math.tan(to_num(x)),
    "atan2": lambda a, b: math.atan2(to_num(a), to_num(b)), "LN2": math.log(2), "LN10": math.log(10), "SQRT2": math.sqrt(2),
})
GLOBALS["Number"].members.update({
    "isFinite": lambda x: is_num(x) and math.isfinite(x), "isSafeInteger": lambda x: is_num(x) and float(x).is_integer() and abs(x) <= 2**53 - 1,
    "MAX_SAFE_INTEGER": 2**53 - 1, "MIN_SAFE_INTEGER": -(2**53 - 1), "EPSILON": 2.0**-52,
    "MAX_VALUE": 1.7976931348623157e308, "MIN_VALUE": 5e-324, "POSITIVE_INFINITY": math.inf, "NEGATIVE_INFINITY": -math.inf, "NaN": math.nan,
})
GLOBALS["String"].members.update({"fromCharCode": lambda *a: "".join(chr(_ti(x) & 0xFFFF) for x in a)})
GLOBALS["Date"].members.update({"parse": B.date_parse, "UTC": B.date_utc, "__call__": lambda *a: B.JSDate.construct([]).js_to_string()})
GLOBALS.update({
    "isFinite": lambda x: is_num(to_num(x)) and math.isfinite(to_num(x)),
    "encodeURI": lambda s: urllib.parse.quote(to_str(s), safe="-_.!~*'();/?:@&=+$,#"),
    "decodeURI": lambda s: urllib.parse.unquote(to_str(s)),
    "Set": Namespace("Set", {}),
    "Map": Namespace("Map", {}),
    "Error": _err_ctor("Error"), "TypeError": _err_ctor("TypeError"), "RangeError": _err_ctor("RangeError"),
    "SyntaxError": _err_ctor("SyntaxError"), "ReferenceError": _err_ctor("ReferenceError"),
    "RegExp": Namespace("RegExp", {}),
    "Promise": Namespace("Promise", {"all": B.promise_all, "allSettled": B.promise_all_settled, "resolve": B.promise_resolve, "reject": B.promise_reject}),
    "Buffer": Namespace("Buffer", {"from": B.JSBuffer.from_, "concat": B.buffer_concat, "byteLength": B.buffer_byte_length,
                                   "isBuffer": lambda x: isinstance(x, B.JSBuffer)}),
    "console": Namespace("console", {"log": B.console_log, "info": B.console_log, "debug": B.console_log, "warn": B.console_warn, "error": B.console_error}),
    "setTimeout": B.set_timeout,
    "clearTimeout": lambda *_: U,
    "structuredClone": B.structured_clone,
    "atob": B.atob,
    "btoa": B.btoa,
    "$if": _if,
    "$ifEmpty": _if_empty,
    "$max": _max,
    "$min": _min,
})


def new(name: str, args: list) -> Any:
    """`new Name(...args)`. Code-node `new Date()` is a mutable JS Date (not Luxon)."""
    if name == "Date":
        return B.JSDate.construct(args)
    if name in ("Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError"):
        e = B.JSErrorObj(args[0] if args else U, name)
        if len(args) > 1 and isinstance(args[1], dict) and "cause" in args[1]:
            e.props["cause"] = args[1]["cause"]
        return e
    if name == "Set":
        return B.JSSet(args[0] if args else U)
    if name == "Map":
        return B.JSMap(args[0] if args else U)
    if name == "RegExp":
        return B.JSRegExp.construct(args)
    if name == "Promise":
        return B.JSPromise.construct(args)
    if name == "Array":
        if len(args) == 1 and is_num(args[0]):
            return [U] * int(args[0])
        return list(args)
    if name == "Object":
        return {}
    raise Unsupported(f"new {name}()")


# ---------------------------------------------------------------- Code-node statements
def set(obj: Any, key: Any, value: Any) -> Any:  # noqa: A001 - mirrors JS `obj[key] = value`
    if obj is None or obj is U:
        raise JSError(f"TypeError: Cannot set properties of {to_str(obj)} (setting '{to_str(key)}')")
    k = _key(key)
    if isinstance(obj, dict):
        obj[to_str(k)] = value
    elif isinstance(obj, list):
        if k == "length":
            n = _ti(value)
            del obj[n:]
            obj.extend([U] * (n - len(obj)))
        elif isinstance(k, int) or (isinstance(k, str) and k.isdigit()):
            i = int(k)
            if i < 0:
                raise Unsupported("negative array index assignment")
            obj.extend([U] * (i + 1 - len(obj)))
            obj[i] = value
        else:
            raise Unsupported(f"setting non-index property '{to_str(k)}' on an array")
    elif hasattr(obj, "js_set"):
        obj.js_set(k, value)
    elif isinstance(obj, (str, bool, int, float)):
        pass  # silently ignored in sloppy-mode JavaScript
    else:
        raise Unsupported(f"setting properties on {type(obj).__name__}")
    return value


def delete(obj: Any, key: Any) -> bool:
    if obj is None or obj is U:
        raise JSError("TypeError: Cannot convert undefined or null to object")
    k = _key(key)
    if isinstance(obj, dict):
        obj.pop(to_str(k), None)
    elif isinstance(obj, list) and isinstance(k, int) and 0 <= k < len(obj):
        obj[k] = U
    return True


def iter_of(v: Any) -> Any:
    return B.iter_js(v)


def for_in_keys(v: Any) -> list:
    if isinstance(v, dict):
        return own_keys(v)
    if isinstance(v, (list, str)):
        return [str(i) for i in range(len(v))]
    return []


def destructurable(v: Any) -> Any:
    if v is None or v is U:
        raise JSError(f"TypeError: Cannot destructure '{to_str(v)}' as it is {to_str(v)}.")
    return v


def obj_rest(o: Any, keys: list) -> dict:
    used = {to_str(k) for k in keys}
    if isinstance(o, dict):
        return {k: v for k, v in o.items() if k not in used}
    if isinstance(o, list):
        return {str(i): v for i, v in enumerate(o) if str(i) not in used}
    return {}


def to_list(v: Any) -> list:
    if v is None or v is U:
        raise JSError(f"TypeError: {to_str(v)} is not iterable")
    return list(B.iter_js(v))


def at(lst: list, i: int) -> Any:
    return lst[i] if i < len(lst) else U


def slice_from(lst: list, i: int) -> list:
    return lst[i:]


def re_spec(pattern: str, flags: str) -> "B.RegexSpec":
    return B.RegexSpec(pattern, flags)


def re_new(spec: "B.RegexSpec") -> "B.JSRegExp":
    return B.JSRegExp(spec)


def has_in(k: Any, o: Any) -> bool:
    if isinstance(o, dict):
        return to_str(k) in o
    if isinstance(o, list):
        kk = _key(k)
        return kk == "length" or (isinstance(kk, int) and 0 <= kk < len(o)) or (isinstance(kk, str) and kk.isdigit() and int(kk) < len(o))
    if o is None or o is U or isinstance(o, (str, bool, int, float)):
        raise JSError(f"TypeError: Cannot use 'in' operator to search for '{to_str(k)}' in {to_str(o)}")
    return get(o, k) is not U


_INSTANCE = {
    "Array": lambda v: isinstance(v, list),
    "Object": lambda v: not (v is None or v is U or isinstance(v, (str, bool, int, float))),
    "Date": lambda v: isinstance(v, B.JSDate),
    "Error": lambda v: isinstance(v, B.JSErrorObj),
    "Set": lambda v: isinstance(v, B.JSSet),
    "Map": lambda v: isinstance(v, B.JSMap),
    "RegExp": lambda v: isinstance(v, B.JSRegExp),
    "Promise": lambda v: isinstance(v, B.JSPromise),
    "Function": callable,
}


def instanceof(v: Any, ctor: Any) -> bool:
    name = getattr(ctor, "name", None)
    if name in ("TypeError", "RangeError", "SyntaxError", "ReferenceError"):
        return isinstance(v, B.JSErrorObj) and v.name == name
    f = _INSTANCE.get(name or "")
    if f is None:
        raise Unsupported(f"instanceof {to_str(name)}")
    return bool(f(v))


def method_supported(name: str) -> bool:
    """Used by tests to keep the compiler's known-method list in sync."""
    return True


Callback = Callable[..., Any]
