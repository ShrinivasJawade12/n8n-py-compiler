"""JavaScript built-in objects used by translated Code nodes: Error, Date, RegExp, Set, Map,
Buffer, Promise and console.

Each class exposes `js_get(key)` / `js_call(name, args)` (and `js_iter()` when iterable) so the
generic property and method helpers in `jsobjects` can use them. Anything not implemented
raises `Unsupported`; it is never approximated silently.
"""
from __future__ import annotations

import base64
import calendar
import datetime as _dt
import logging
import re
from typing import Any

from .jsvalues import U, JSError, Unsupported, is_num, norm, num_to_str, strict_eq, to_num, to_str, truthy

log = logging.getLogger("n8n2py.code")


def _cb(f: Any, *args: Any) -> Any:
    from .jsobjects import apply_js

    return apply_js(f, args)


def finditer_js(rx: "re.Pattern[str]", s: str) -> list:
    """All matches as JavaScript's global matching finds them: after an empty match the
    search restarts one character later (Python would also allow a match right after a
    non-empty one, which JavaScript does not)."""
    out, pos = [], 0
    while pos <= len(s):
        m = rx.search(s, pos)
        if not m:
            break
        out.append(m)
        pos = m.end() if m.end() > m.start() else m.end() + 1
    return out


def _same(a: Any, b: Any) -> bool:
    """SameValueZero (Set/Map keys, includes)."""
    if is_num(a) and is_num(b) and a != a and b != b:
        return True
    return strict_eq(a, b)


def _hkey(v: Any) -> Any:
    if is_num(v):
        return ("n", float(v)) if v == v else ("nan",)
    if isinstance(v, (str, bool)) or v is None or v is U:
        return (type(v).__name__, v)
    return ("o", id(v))


# ---------------------------------------------------------------- Error
class JSErrorObj:
    def __init__(self, message: Any = U, name: str = "Error") -> None:
        self.message = "" if message is U else to_str(message)
        self.name = name
        self.props: dict[str, Any] = {}

    @property
    def stack(self) -> str:
        return f"{self.name}: {self.message}\n    at Code node"

    def js_get(self, k: Any) -> Any:
        if k == "message":
            return self.message
        if k == "name":
            return self.name
        if k == "stack":
            return self.stack
        return self.props.get(to_str(k), U)

    def js_set(self, k: Any, v: Any) -> None:
        if k == "message":
            self.message = to_str(v)
        elif k == "name":
            self.name = to_str(v)
        else:
            self.props[to_str(k)] = v

    def js_call(self, name: str, args: list) -> Any:
        if name == "toString":
            return self.js_to_string()
        raise Unsupported(f"Error.prototype.{name}")

    def js_to_string(self) -> str:
        return f"{self.name}: {self.message}" if self.message else self.name

    def js_to_json(self) -> Any:
        return dict(self.props)


# ---------------------------------------------------------------- Date
_DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
_UTC = _dt.timezone.utc
_EPOCH = _dt.datetime(1970, 1, 1, tzinfo=_UTC)


def _now_ms() -> int:
    return int(_dt.datetime.now(_UTC).timestamp() * 1000)


def _from_parts(y: Any, mo: Any, d: Any = 1, h: Any = 0, mi: Any = 0, s: Any = 0, ms: Any = 0) -> float:
    vals = [to_num(x) for x in (y, mo, d, h, mi, s, ms)]
    if any(not is_num(v) or v != v or v in (float("inf"), float("-inf")) for v in vals):
        return float("nan")
    y_, mo_, d_, h_, mi_, s_, ms_ = (int(v) for v in vals)
    if 0 <= y_ <= 99:
        y_ += 1900
    y_ += mo_ // 12
    mo_ %= 12
    days = (_dt.date(y_, mo_ + 1, 1) - _dt.date(1970, 1, 1)).days + d_ - 1
    return ((days * 24 + h_) * 60 + mi_) * 60_000 + s_ * 1000 + ms_


_ISO = re.compile(
    r"^([+-]\d{6}|\d{4})(?:-(\d\d)(?:-(\d\d))?)?"
    r"(?:[T ](\d\d):(\d\d)(?::(\d\d)(?:\.(\d{1,9}))?)?)?\s*(Z|[+-]\d\d:?\d\d)?$"
)


def _parse(s: str) -> float:
    s = s.strip()
    m = _ISO.match(s)
    if m:
        y, mo, d, h, mi, sec, frac, tz = m.groups()
        ms = _from_parts(int(y), int(mo or 1) - 1, int(d or 1), int(h or 0), int(mi or 0), int(sec or 0), int((frac or "0")[:3].ljust(3, "0")))
        if tz and tz != "Z":
            sign = 1 if tz[0] == "+" else -1
            tz = tz[1:].replace(":", "")
            ms -= sign * (int(tz[:2]) * 60 + int(tz[2:])) * 60_000
        # Date-only forms are UTC in JS; date-time forms without offset are local time,
        # and the runtime's local time zone is UTC.
        return ms
    for fmt in ("%a, %d %b %Y %H:%M:%S GMT", "%a %b %d %Y %H:%M:%S", "%B %d, %Y", "%b %d, %Y", "%m/%d/%Y", "%Y/%m/%d"):
        try:
            d = _dt.datetime.strptime(s.split(" GMT")[0] if fmt == "%a %b %d %Y %H:%M:%S" else s, fmt)
            return (d.replace(tzinfo=_UTC) - _EPOCH).total_seconds() * 1000
        except ValueError:
            continue
    raise Unsupported(f"Date string format '{s}' (only ISO 8601 and a few common forms are supported)")


class JSDate:
    """A JavaScript `Date`. Local time is UTC (n8n's default for unset time zones)."""

    def __init__(self, ms: float) -> None:
        self.ms = float(ms) if ms == ms and abs(ms) <= 8.64e15 else float("nan")

    @classmethod
    def construct(cls, args: list) -> "JSDate":
        if not args:
            return cls(_now_ms())
        if len(args) == 1:
            v = args[0]
            if isinstance(v, JSDate):
                return cls(v.ms)
            vo = getattr(v, "js_value_of", None)
            if vo is not None and not isinstance(v, str):
                return cls(vo())
            if isinstance(v, str):
                return cls(_parse(v))
            n = to_num(v)
            return cls(int(n) if is_num(n) and n == n else float("nan"))
        return cls(_from_parts(*args))

    def _dt(self) -> _dt.datetime:
        if self.ms != self.ms:
            raise JSError("RangeError: Invalid time value")
        return _EPOCH + _dt.timedelta(milliseconds=self.ms)

    def iso(self) -> str:
        d = self._dt()
        return d.strftime("%Y-%m-%dT%H:%M:%S.") + f"{d.microsecond // 1000:03d}Z"

    def js_value_of(self) -> Any:
        return norm(self.ms)

    def js_to_json(self) -> Any:
        return None if self.ms != self.ms else self.iso()

    def js_to_string(self) -> str:
        if self.ms != self.ms:
            return "Invalid Date"
        d = self._dt()
        return f"{_DAYS[d.weekday()]} {_MONTHS[d.month - 1]} {d.day:02d} {d.year:04d} {d:%H:%M:%S} GMT+0000 (Coordinated Universal Time)"

    def js_get(self, k: Any) -> Any:
        return U

    def _set(self, args: list, idx: int, n: int) -> Any:
        d = self._dt()
        parts = [d.year, d.month - 1, d.day, d.hour, d.minute, d.second, d.microsecond // 1000]
        for j, a in enumerate(args[:n]):
            parts[idx + j] = to_num(a)
        self.ms = _from_parts(*parts)
        return norm(self.ms)

    def js_call(self, name: str, args: list) -> Any:
        if name in ("getTime", "valueOf"):
            return norm(self.ms)
        if name in ("toISOString", "toJSON"):
            if name == "toJSON" and self.ms != self.ms:
                return None
            return self.iso()
        if name == "toString":
            return self.js_to_string()
        if name == "toUTCString":
            d = self._dt()
            return f"{_DAYS[d.weekday()]}, {d.day:02d} {_MONTHS[d.month - 1]} {d.year:04d} {d:%H:%M:%S} GMT"
        if name == "toDateString":
            d = self._dt()
            return f"{_DAYS[d.weekday()]} {_MONTHS[d.month - 1]} {d.day:02d} {d.year:04d}"
        if name in ("toLocaleDateString", "toLocaleString", "toLocaleTimeString") and not args:
            d = self._dt()
            date = f"{d.month}/{d.day}/{d.year}"
            hh = d.hour % 12 or 12
            time = f"{hh}:{d.minute:02d}:{d.second:02d} {'AM' if d.hour < 12 else 'PM'}"
            return {"toLocaleDateString": date, "toLocaleTimeString": time}.get(name, f"{date}, {time}")
        if name == "getTimezoneOffset":
            return 0
        if self.ms != self.ms and name.startswith("get"):
            return float("nan")
        getters = {
            "FullYear": lambda d: d.year,
            "Month": lambda d: d.month - 1,
            "Date": lambda d: d.day,
            "Day": lambda d: (d.weekday() + 1) % 7,
            "Hours": lambda d: d.hour,
            "Minutes": lambda d: d.minute,
            "Seconds": lambda d: d.second,
            "Milliseconds": lambda d: d.microsecond // 1000,
        }
        for prefix in ("getUTC", "get"):
            if name.startswith(prefix) and name[len(prefix) :] in getters:
                return getters[name[len(prefix) :]](self._dt())
        setters = {"FullYear": (0, 3), "Month": (1, 2), "Date": (2, 1), "Hours": (3, 4), "Minutes": (4, 3), "Seconds": (5, 2), "Milliseconds": (6, 1)}
        for prefix in ("setUTC", "set"):
            if name.startswith(prefix) and name[len(prefix) :] in setters:
                idx, n = setters[name[len(prefix) :]]
                return self._set(args, idx, n)
        if name == "setTime":
            self.ms = to_num(args[0]) if args else float("nan")
            return norm(self.ms)
        raise Unsupported(f"Date.prototype.{name}")


def date_parse(s: Any) -> Any:
    try:
        return norm(_parse(to_str(s)))
    except Unsupported:
        raise
    except Exception:
        return float("nan")


def date_utc(*a: Any) -> Any:
    return norm(_from_parts(*a)) if a else float("nan")


# ---------------------------------------------------------------- RegExp
_LINE_END = "\\n\\r\\u2028\\u2029"


def _convert_regex(src: str, flags: str) -> str:
    """JavaScript regex source → Python `re` source with the same meaning."""
    out: list[str] = []
    i, n = 0, len(src)
    in_class = False
    dotall = "s" in flags
    multiline = "m" in flags
    while i < n:
        c = src[i]
        if c == "\\" and i + 1 < n:
            e = src[i + 1]
            i += 2
            if e == "d":
                out.append("0-9" if in_class else "[0-9]")
            elif e == "D":
                if in_class:
                    raise Unsupported("regex \\D inside a character class")
                out.append("[^0-9]")
            elif e == "w":
                out.append("A-Za-z0-9_" if in_class else "[A-Za-z0-9_]")
            elif e == "W":
                if in_class:
                    raise Unsupported("regex \\W inside a character class")
                out.append("[^A-Za-z0-9_]")
            elif e == "/":
                out.append("/")
            elif e == "k" and i < n and src[i] == "<":
                j = src.index(">", i)
                out.append(f"(?P={src[i + 1 : j]})")
                i = j + 1
            elif e == "u" and i < n and src[i] == "{":
                j = src.index("}", i)
                out.append(re.escape(chr(int(src[i + 1 : j], 16))))
                i = j + 1
            elif e == "c" and i < n:
                out.append(re.escape(chr(ord(src[i]) % 32)))
                i += 1
            elif e in "pP" and i < n and src[i] == "{":
                raise Unsupported("regex Unicode property escapes (\\p{...})")
            elif e == "0" and not (i < n and src[i].isdigit()):
                out.append("\\x00")
            else:
                out.append("\\" + e)
            continue
        if in_class:
            if c == "]":
                in_class = False
            elif c == "[":
                c = "\\["
            out.append(c)
            i += 1
            continue
        if c == "[":
            if src.startswith("[^]", i):
                out.append("[\\s\\S]")
                i += 3
                continue
            if src.startswith("[]", i):
                out.append("(?!)")
                i += 2
                continue
            in_class = True
            out.append("[")
            i += 1
            if i < n and src[i] == "^":
                out.append("^")
                i += 1
            if i < n and src[i] == "]":
                out.append("\\]")
                i += 1
            continue
        if c == "(" and src.startswith("(?<", i) and not src.startswith("(?<=", i) and not src.startswith("(?<!", i):
            out.append("(?P<")
            i += 3
            continue
        if c == ".":
            out.append("[\\s\\S]" if dotall else f"[^{_LINE_END}]")
        elif c == "$":
            out.append(f"(?=[{_LINE_END}]|\\Z)" if multiline else "\\Z")
        elif c == "^" and multiline:
            out.append(f"(?:(?<=[{_LINE_END}])|\\A)")
        else:
            out.append(c)
        i += 1
    return "".join(out)


class RegexSpec:
    __slots__ = ("source", "flags", "compiled")

    def __init__(self, source: str, flags: str) -> None:
        self.source, self.flags = source, flags
        bad = set(flags) - set("gimsuyd")
        if bad:
            raise JSError(f"SyntaxError: Invalid regular expression flags '{flags}'")
        try:
            self.compiled = re.compile(_convert_regex(source, flags), re.IGNORECASE if "i" in flags else 0)
        except (re.error, ValueError) as e:
            raise Unsupported(f"regular expression /{source}/{flags}: {e}") from e


class MatchArray(list):
    """A RegExp match result: an array with `index`, `input` and `groups`."""

    def __init__(self, m: "re.Match[str]") -> None:
        super().__init__([m.group(0)] + [U if g is None else g for g in m.groups()])
        self.js_props: dict[str, Any] = {
            "index": m.start(),
            "input": m.string,
            "groups": {k: (U if v is None else v) for k, v in m.groupdict().items()} if m.re.groupindex else U,
        }


class JSRegExp:
    def __init__(self, spec: RegexSpec) -> None:
        self.spec = spec
        self.last_index = 0

    @classmethod
    def construct(cls, args: list) -> "JSRegExp":
        p = args[0] if args else ""
        if isinstance(p, JSRegExp):
            return cls(RegexSpec(p.spec.source, to_str(args[1]) if len(args) > 1 and args[1] is not U else p.spec.flags))
        flags = to_str(args[1]) if len(args) > 1 and args[1] is not U else ""
        return cls(RegexSpec("(?:)" if p is U else to_str(p), flags))

    @property
    def glob(self) -> bool:
        return "g" in self.spec.flags or "y" in self.spec.flags

    def js_to_string(self) -> str:
        return f"/{self.spec.source}/{self.spec.flags}"

    def js_to_json(self) -> Any:
        return {}

    def js_get(self, k: Any) -> Any:
        return {
            "source": self.spec.source,
            "flags": self.spec.flags,
            "global": "g" in self.spec.flags,
            "ignoreCase": "i" in self.spec.flags,
            "multiline": "m" in self.spec.flags,
            "sticky": "y" in self.spec.flags,
            "lastIndex": self.last_index,
        }.get(k, U)

    def js_set(self, k: Any, v: Any) -> None:
        if k == "lastIndex":
            self.last_index = int(to_num(v))
        else:
            raise Unsupported(f"setting RegExp.{to_str(k)}")

    def _search(self, s: str, pos: int) -> "re.Match[str] | None":
        if "y" in self.spec.flags:
            return self.spec.compiled.match(s, pos)
        return self.spec.compiled.search(s, pos)

    def exec(self, s: str) -> Any:
        pos = self.last_index if self.glob else 0
        if pos > len(s):
            self.last_index = 0
            return None
        m = self._search(s, pos)
        if not m:
            if self.glob:
                self.last_index = 0
            return None
        if self.glob:
            self.last_index = m.end() if m.end() > m.start() else m.end() + 1
        return MatchArray(m)

    def js_call(self, name: str, args: list) -> Any:
        s = to_str(args[0]) if args else "undefined"
        if name == "test":
            return self.exec(s) is not None
        if name == "exec":
            return self.exec(s)
        if name == "toString":
            return self.js_to_string()
        raise Unsupported(f"RegExp.prototype.{name}")


def _expand(template: str, m: "re.Match[str]") -> str:
    """JS replacement patterns: $$, $&, $`, $', $1..$99, $<name>."""
    out: list[str] = []
    i, n = 0, len(template)
    ng = len(m.groups())
    while i < n:
        c = template[i]
        if c != "$" or i + 1 >= n:
            out.append(c)
            i += 1
            continue
        e = template[i + 1]
        if e == "$":
            out.append("$")
            i += 2
        elif e == "&":
            out.append(m.group(0))
            i += 2
        elif e == "`":
            out.append(m.string[: m.start()])
            i += 2
        elif e == "'":
            out.append(m.string[m.end() :])
            i += 2
        elif e.isdigit():
            two = template[i + 1 : i + 3]
            if len(two) == 2 and two.isdigit() and 0 < int(two) <= ng:
                out.append(m.group(int(two)) or "")
                i += 3
            elif 0 < int(e) <= ng:
                out.append(m.group(int(e)) or "")
                i += 2
            else:
                out.append("$" + e)
                i += 2
        elif e == "<" and m.re.groupindex and ">" in template[i:]:
            j = template.index(">", i)
            out.append(m.groupdict().get(template[i + 2 : j]) or "")
            i = j + 1
        else:
            out.append("$")
            i += 1
    return "".join(out)


def _replacement(m: "re.Match[str]", repl: Any) -> str:
    if callable(repl):
        groups = [U if g is None else g for g in m.groups()]
        extra: list[Any] = [m.start(), m.string]
        if m.re.groupindex:
            extra.append({k: (U if v is None else v) for k, v in m.groupdict().items()})
        return to_str(repl(m.group(0), *groups, *extra))
    return _expand(to_str(repl), m)


def str_replace(s: str, pat: Any, repl: Any, all_: bool) -> str:
    if isinstance(pat, JSRegExp):
        if all_ and "g" not in pat.spec.flags:
            raise JSError("TypeError: replaceAll must be called with a global RegExp")
        if "g" in pat.spec.flags:
            pat.last_index = 0
            ms = finditer_js(pat.spec.compiled, s)
        else:
            m1 = pat.spec.compiled.search(s)
            ms = [m1] if m1 else []
        out, last = [], 0
        for m in ms:
            out.append(s[last : m.start()])
            out.append(_replacement(m, repl))
            last = m.end()
        out.append(s[last:])
        return "".join(out)
    p = to_str(pat)
    lit = re.compile(re.escape(p))
    return lit.sub(lambda m: _replacement(m, repl), s, count=0 if all_ else 1)


def str_match(s: str, pat: Any) -> Any:
    r = pat if isinstance(pat, JSRegExp) else JSRegExp(RegexSpec("(?:)" if pat is U else to_str(pat), ""))
    if "g" in r.spec.flags:
        r.last_index = 0
        found = [m.group(0) for m in finditer_js(r.spec.compiled, s)]
        return found or None
    return r.exec(s)


def str_match_all(s: str, pat: Any) -> list:
    if not isinstance(pat, JSRegExp) or "g" not in pat.spec.flags:
        raise JSError("TypeError: String.prototype.matchAll called with a non-global RegExp argument")
    return [MatchArray(m) for m in finditer_js(pat.spec.compiled, s)]


def str_search(s: str, pat: Any) -> int:
    r = pat if isinstance(pat, JSRegExp) else JSRegExp(RegexSpec(to_str(pat), ""))
    m = r.spec.compiled.search(s)
    return m.start() if m else -1


def str_split(s: str, sep: Any, limit: Any) -> list:
    lim = None if limit is U else int(to_num(limit)) & 0xFFFFFFFF
    if sep is U:
        parts: list[Any] = [s]
    elif isinstance(sep, JSRegExp):
        if s == "":
            parts = [] if sep.spec.compiled.fullmatch(s) else [s]
        else:
            parts, last = [], 0
            for m in sep.spec.compiled.finditer(s):
                if m.end() == m.start() and (m.start() == 0 or m.start() >= len(s)):
                    continue
                if m.end() == m.start() == last and last != 0:
                    continue
                parts.append(s[last : m.start()])
                parts.extend(U if g is None else g for g in m.groups())
                last = m.end()
            parts.append(s[last:])
    else:
        t = to_str(sep)
        parts = list(s) if t == "" else s.split(t)
    return parts if lim is None else parts[:lim]


# ---------------------------------------------------------------- Set / Map
class JSSet:
    def __init__(self, items: Any = U) -> None:
        self.d: dict[Any, Any] = {}
        if items is not U and items is not None:
            for x in iter_js(items):
                self.d.setdefault(_hkey(x), x)

    def js_iter(self) -> list:
        return list(self.d.values())

    def js_to_json(self) -> Any:
        return {}

    def js_to_string(self) -> str:
        return "[object Set]"

    def js_get(self, k: Any) -> Any:
        return len(self.d) if k == "size" else U

    def js_call(self, name: str, args: list) -> Any:
        a = args[0] if args else U
        if name == "add":
            self.d.setdefault(_hkey(a), a)
            return self
        if name == "has":
            return _hkey(a) in self.d
        if name == "delete":
            return self.d.pop(_hkey(a), _MISSING) is not _MISSING
        if name == "clear":
            self.d.clear()
            return U
        if name in ("values", "keys"):
            return list(self.d.values())
        if name == "entries":
            return [[v, v] for v in self.d.values()]
        if name == "forEach":
            for v in list(self.d.values()):
                _cb(a, v, v, self)
            return U
        raise Unsupported(f"Set.prototype.{name}")


_MISSING = object()


class JSMap:
    def __init__(self, items: Any = U) -> None:
        self.d: dict[Any, tuple[Any, Any]] = {}
        if items is not U and items is not None:
            for e in iter_js(items):
                k = e[0] if isinstance(e, list) and e else U
                v = e[1] if isinstance(e, list) and len(e) > 1 else U
                self.d[_hkey(k)] = (k, v)

    def js_iter(self) -> list:
        return [[k, v] for k, v in self.d.values()]

    def js_to_json(self) -> Any:
        return {}

    def js_to_string(self) -> str:
        return "[object Map]"

    def js_get(self, k: Any) -> Any:
        return len(self.d) if k == "size" else U

    def js_call(self, name: str, args: list) -> Any:
        a = args[0] if args else U
        if name == "set":
            self.d[_hkey(a)] = (a, args[1] if len(args) > 1 else U)
            return self
        if name == "get":
            return self.d.get(_hkey(a), (U, U))[1]
        if name == "has":
            return _hkey(a) in self.d
        if name == "delete":
            return self.d.pop(_hkey(a), _MISSING) is not _MISSING
        if name == "clear":
            self.d.clear()
            return U
        if name == "keys":
            return [k for k, _ in self.d.values()]
        if name == "values":
            return [v for _, v in self.d.values()]
        if name == "entries":
            return self.js_iter()
        if name == "forEach":
            for k, v in list(self.d.values()):
                _cb(a, v, k, self)
            return U
        raise Unsupported(f"Map.prototype.{name}")


def iter_js(v: Any) -> Any:
    """Values produced by `for (x of v)` / spread."""
    if isinstance(v, list):
        i = 0
        while i < len(v):  # live iteration, as in JavaScript
            yield v[i]
            i += 1
        return
    if isinstance(v, str):
        yield from v
        return
    it = getattr(v, "js_iter", None)
    if it is not None:
        yield from it()
        return
    raise JSError(f"TypeError: {to_str(v) if v is None or v is U else 'object'} is not iterable")


# ---------------------------------------------------------------- Buffer
_ENC = {"utf8": "utf-8", "utf-8": "utf-8", "ascii": "ascii", "latin1": "latin-1", "binary": "latin-1"}


class JSBuffer:
    def __init__(self, b: bytes) -> None:
        self.b = b

    @staticmethod
    def from_(v: Any, enc: Any = U) -> "JSBuffer":
        if isinstance(v, JSBuffer):
            return JSBuffer(v.b)
        if isinstance(v, list):
            return JSBuffer(bytes(int(to_num(x)) & 0xFF for x in v))
        e = "utf8" if enc is U else to_str(enc).lower()
        s = to_str(v)
        if e in ("base64", "base64url"):
            s = s.replace("-", "+").replace("_", "/")
            s = re.sub(r"[^A-Za-z0-9+/]", "", s)
            return JSBuffer(base64.b64decode(s + "=" * (-len(s) % 4)))
        if e == "hex":
            m = re.match(r"(?:[0-9a-fA-F]{2})*", s)
            return JSBuffer(bytes.fromhex(m.group(0) if m else ""))
        if e in _ENC:
            return JSBuffer(s.encode(_ENC[e], errors="replace"))
        raise Unsupported(f"Buffer encoding '{e}'")

    def to_string(self, enc: Any = U) -> str:
        e = "utf8" if enc is U else to_str(enc).lower()
        if e == "base64":
            return base64.b64encode(self.b).decode()
        if e == "base64url":
            return base64.urlsafe_b64encode(self.b).decode().rstrip("=")
        if e == "hex":
            return self.b.hex()
        if e in _ENC:
            return self.b.decode(_ENC[e], errors="replace")
        raise Unsupported(f"Buffer encoding '{e}'")

    def js_iter(self) -> list:
        return list(self.b)

    def js_to_string(self) -> str:
        return self.to_string()

    def js_to_json(self) -> Any:
        return {"type": "Buffer", "data": list(self.b)}

    def js_get(self, k: Any) -> Any:
        if k == "length":
            return len(self.b)
        if is_num(k) and 0 <= int(k) < len(self.b):
            return self.b[int(k)]
        return U

    def js_call(self, name: str, args: list) -> Any:
        if name == "toString":
            return self.to_string(args[0] if args else U)
        if name == "toJSON":
            return self.js_to_json()
        if name == "slice":
            s = int(to_num(args[0])) if args else 0
            e = int(to_num(args[1])) if len(args) > 1 and args[1] is not U else len(self.b)
            return JSBuffer(self.b[s:e])
        raise Unsupported(f"Buffer.prototype.{name}")


def buffer_concat(bufs: Any, *_: Any) -> JSBuffer:
    return JSBuffer(b"".join(b.b for b in bufs if isinstance(b, JSBuffer)))


def buffer_byte_length(v: Any, enc: Any = U) -> int:
    return len(JSBuffer.from_(v, enc).b)


# ---------------------------------------------------------------- Promise
class JSPromise:
    """An already-settled promise. Code-node code runs sequentially, so a promise settles as
    soon as its executor or the awaitable it wraps finishes."""

    def __init__(self, value: Any = U, error: Any = None, pending: Any = None) -> None:
        self.value, self.error, self.pending = value, error, pending

    async def settle(self) -> Any:
        from .jsvalues import JSThrow, await_

        if self.pending is not None:
            p, self.pending = self.pending, None
            try:
                self.value = await await_(p)
            except JSError as e:
                if not isinstance(e, Unsupported):
                    self.error = e
                else:
                    raise
        if self.error is not None:
            raise self.error if isinstance(self.error, BaseException) else JSThrow(self.error)
        return self.value

    def js_settled(self) -> Any:
        return self.settle()

    def js_to_json(self) -> Any:
        return {}

    def js_get(self, k: Any) -> Any:
        return U

    def js_call(self, name: str, args: list) -> Any:
        raise Unsupported(f"Promise.prototype.{name} (use await)")

    @classmethod
    def construct(cls, args: list) -> "JSPromise":
        if not args or not callable(args[0]):
            raise JSError("TypeError: Promise resolver is not a function")
        p = cls()
        done = [False]

        def resolve(v: Any = U, *_: Any) -> Any:
            if not done[0]:
                done[0] = True
                if isinstance(v, JSPromise) or hasattr(v, "__await__"):
                    p.pending = v
                else:
                    p.value = v
            return U

        def reject(e: Any = U, *_: Any) -> Any:
            if not done[0]:
                done[0] = True
                p.error = e
            return U

        try:
            r = args[0](resolve, reject)
            if hasattr(r, "__await__"):
                raise Unsupported("async Promise executor")
        except Unsupported:
            raise
        except JSError as e:
            from .jsvalues import caught

            reject(caught(e))
        if not done[0]:
            raise Unsupported("a Promise whose executor does not settle synchronously")
        return p


async def promise_all(values: Any) -> list:
    from .jsvalues import await_

    return [await await_(v) for v in iter_js(values)]


async def promise_all_settled(values: Any) -> list:
    from .jsvalues import await_, caught

    out: list[Any] = []
    for v in iter_js(values):
        try:
            out.append({"status": "fulfilled", "value": await await_(v)})
        except JSError as e:
            out.append({"status": "rejected", "reason": caught(e)})
    return out


def promise_resolve(v: Any = U) -> JSPromise:
    return v if isinstance(v, JSPromise) else JSPromise(pending=v) if hasattr(v, "__await__") else JSPromise(v)


def promise_reject(e: Any = U) -> JSPromise:
    return JSPromise(error=e)


def set_timeout(f: Any, *_: Any) -> int:
    """Timers fire immediately: generated workflows never sleep inside Code nodes."""
    if callable(f):
        f()
    return 0


# ---------------------------------------------------------------- console
def _fmt(args: tuple) -> str:
    from .jsvalues import json_stringify

    return " ".join(a if isinstance(a, str) else to_str(json_stringify(a) if isinstance(a, (dict, list)) else a) for a in args)


def console_log(*a: Any) -> Any:
    log.info(_fmt(a))
    return U


def console_warn(*a: Any) -> Any:
    log.warning(_fmt(a))
    return U


def console_error(*a: Any) -> Any:
    log.error(_fmt(a))
    return U


def structured_clone(v: Any) -> Any:
    if isinstance(v, dict):
        return {k: structured_clone(x) for k, x in v.items()}
    if isinstance(v, list):
        return [structured_clone(x) for x in v]
    if isinstance(v, JSDate):
        return JSDate(v.ms)
    if isinstance(v, (JSSet, JSMap)):
        c = type(v)()
        c.d = {k: structured_clone(x) for k, x in v.d.items()}
        return c
    if callable(v):
        raise JSError("DataCloneError: function could not be cloned")
    return v


def btoa(s: Any) -> str:
    t = to_str(s)
    if any(ord(c) > 255 for c in t):
        raise JSError("InvalidCharacterError: Invalid character")
    return base64.b64encode(t.encode("latin-1")).decode()


def atob(s: Any) -> str:
    t = re.sub(r"\s", "", to_str(s))
    try:
        return base64.b64decode(t + "=" * (-len(t) % 4), validate=True).decode("latin-1")
    except Exception as e:
        raise JSError("InvalidCharacterError: The string to be decoded is not correctly encoded.") from e


def calendar_days(y: int, m: int) -> int:
    return calendar.monthrange(y, m)[1]


__all__ = ["JSErrorObj", "JSDate", "JSRegExp", "RegexSpec", "JSSet", "JSMap", "JSBuffer", "JSPromise", "iter_js", "truthy", "num_to_str"]
