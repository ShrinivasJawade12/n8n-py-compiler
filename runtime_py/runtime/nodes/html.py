"""HTML node (n8n 2.50.11 packages/nodes-base/nodes/Html): generate a template, extract content
with CSS selectors (cheerio there, BeautifulSoup + html5lib here, both spec HTML parsers),
convert items to a table."""
from __future__ import annotations

import re
from typing import Any

from .. import binary as B
from .. import lodash
from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, to_json_value, to_str

Outputs = list[list[Item]]


def _p(ctx: NodeContext, params: dict, path: str, items: list[Item], i: int, default: Any) -> Any:
    return to_json_value(ctx.param(params, path, items[i] if items else None, i, default))


# ----------------------------------------------------------------------------- parsing / serializing
def _soup(html: str) -> Any:
    from bs4 import BeautifulSoup

    # HTML input-stream preprocessing: CR LF and CR become LF (parse5 does the same).
    html = html.replace("\r\n", "\n").replace("\r", "\n")
    return BeautifulSoup(html, "html5lib", multi_valued_attributes=None)


def _formatter() -> Any:
    from bs4.formatter import HTMLFormatter

    def text(s: str) -> str:
        return s.replace("&", "&amp;").replace("\xa0", "&nbsp;").replace("<", "&lt;").replace(">", "&gt;")

    class Parse5(HTMLFormatter):
        """parse5's serializer: text escapes & NBSP < >, attribute values & NBSP ", no `/>`."""

        def attributes(self, tag: Any) -> Any:
            return list(tag.attrs.items()) if tag.attrs else []  # source order, not sorted

        def attribute_value(self, value: str) -> str:
            return value.replace("&", "&amp;").replace("\xa0", "&nbsp;").replace('"', "&quot;")

    return Parse5(entity_substitution=text, void_element_close_prefix=None, empty_attributes_are_booleans=False)


def _inner_html(el: Any) -> str:
    return el.decode_contents(formatter=_formatter())


def _select(root: Any, selector: str) -> list[Any]:
    if not selector:
        return []
    import soupsieve

    try:
        return list(root.select(selector))
    except soupsieve.SelectorSyntaxError as e:
        raise Unsupported(f"CSS selector '{selector}' (cheerio/jQuery-only syntax?): {e}") from None


def _text_content(els: list[Any]) -> str:
    return "".join(el.get_text() for el in els)


def _val(el: Any) -> Any:
    """cheerio .val() for the first element."""
    name = el.name
    if name == "select":
        chosen = [o for o in el.find_all("option") if o.has_attr("selected")]
        if el.has_attr("multiple"):
            return ",".join(_option_value(o) for o in chosen)
        if not chosen:
            first = el.find("option")
            return _option_value(first) if first else U
        return _option_value(chosen[0])
    if name == "textarea":
        return el.get_text()
    if name == "option":
        return _option_value(el)
    if name == "input":
        return el.get("value", U)
    return U


def _option_value(o: Any) -> str:
    return o.get("value") if o.has_attr("value") else o.get_text()


def _get_value(els: list[Any], vd: dict, opts: dict, version: float) -> Any:
    kind = vd.get("returnValue", "text")
    first = els[0] if els else None
    if kind == "attribute":
        if first is None:
            return U
        name = vd.get("attribute")
        if name is None or name == "":
            return dict(first.attrs) if name is None else first.attrs.get("", U)
        value = first.attrs.get(name, U)
    elif kind == "html":
        value = _inner_html(first) if first is not None else ""
        if value == "":
            return U
    elif kind == "value":
        if first is None:
            return U
        value = _val(first)
    else:
        if version <= 1.1:
            value = _text_content(els)
            if value == "":
                return U
        else:
            skip = [s.strip() for s in vd.get("skipSelectors", "").split(",")] if vd.get("skipSelectors") else []
            value = html_to_text(_inner_html(first) if first is not None else "", skip)
    if value is U or not isinstance(value, str):
        return value
    if opts.get("trimValues"):
        value = value.strip()
    if opts.get("cleanUpText"):
        value = re.sub(r"\s+", " ", re.sub(r"(\r\n|\n|\r)", "", re.sub(r"^\s+|\s+$", "", value)))
    return value


# ----------------------------------------------------------------------------- html-to-text
_HEADINGS = {"h1", "h2", "h3", "h4", "h5", "h6"}
_BLOCKS = {"address", "article", "aside", "div", "dl", "dt", "dd", "fieldset", "figcaption", "figure", "footer", "form",
           "header", "main", "nav", "section", "table", "tr", "thead", "tbody", "tfoot", "caption", "details", "summary"}
_SKIP = {"script", "style", "head", "title", "noscript", "template"}


class _Text:
    """A small version of html-to-text's BlockTextBuilder: blocks separated by the larger of the
    previous block's trailing and the next block's leading line breaks, inline whitespace
    collapsed, lines word-wrapped at 80 characters."""

    WRAP = 80

    def __init__(self) -> None:
        self.out = ""
        self.pending = 0
        self.inline: list[str] = []
        self.upper = 0
        self.prefix: list[str] = []
        self.item = ""  # list-item marker for the next line, kept as is (not trimmed)

    def add(self, s: str, raw: bool = False) -> None:
        if self.upper:
            s = s.upper()
        self.inline.append(s if raw else re.sub(r"[ \t\n\r\f]+", " ", s))

    def newline(self) -> None:
        self.inline.append("\n")

    def flush(self) -> None:
        text = "".join(self.inline)
        self.inline = []
        lines = [ln.strip(" ") for ln in text.split("\n")]
        while lines and not lines[0]:
            lines.pop(0)
        while lines and not lines[-1]:
            lines.pop()
        if not lines:
            return
        wrapped: list[str] = []
        for ln in lines:
            wrapped.extend(self._wrap(ln))
        pre = "".join(self.prefix)
        if self.item:
            item, self.item = self.item, ""
            wrapped = [item + wrapped[0]] + [" " * len(item) + w for w in wrapped[1:]]
        self.emit("\n".join(pre + w for w in wrapped))

    def _wrap(self, line: str) -> list[str]:
        width = self.WRAP - len("".join(self.prefix)) - len(self.item)
        words, out, cur = line.split(" "), [], ""
        for w in words:
            if not w:
                continue
            if cur and len(cur) + 1 + len(w) > width:
                out.append(cur)
                cur = w
            else:
                cur = f"{cur} {w}" if cur else w
        if cur:
            out.append(cur)
        return out or [""]

    def emit(self, text: str) -> None:
        if self.out:
            self.out += "\n" * max(self.pending, 1)
        self.out += text
        self.pending = 0

    def open_block(self, leading: int) -> None:
        self.flush()
        self.pending = max(self.pending, leading) if self.out else 0

    def close_block(self, trailing: int) -> None:
        self.flush()
        self.pending = max(self.pending, trailing) if self.out else 0


def html_to_text(html: str, skip: list[str]) -> str:
    soup = _soup(html)
    for sel in skip:
        for el in _select(soup, sel):
            el.decompose()
    base = soup.body if soup.body is not None else soup
    t = _Text()
    _walk(base, t, {"list": None})
    t.flush()
    return t.out


def _walk(node: Any, t: _Text, state: dict) -> None:
    from bs4 import Comment, NavigableString, Tag

    for child in list(node.children):
        if isinstance(child, Comment):
            continue
        if isinstance(child, NavigableString):
            t.add(str(child))
            continue
        if not isinstance(child, Tag):
            continue
        name = child.name
        if name in _SKIP:
            continue
        if name == "br":
            t.newline()
        elif name in _HEADINGS:
            t.open_block(3)
            t.upper += 1
            _walk(child, t, state)
            t.upper -= 1
            t.close_block(2)
        elif name == "p":
            t.open_block(2)
            _walk(child, t, state)
            t.close_block(2)
        elif name == "blockquote":
            t.open_block(2)
            t.prefix.append("> ")
            _walk(child, t, state)
            t.flush()
            t.prefix.pop()
            t.close_block(2)
        elif name == "pre":
            t.open_block(2)
            t.add(child.get_text(), raw=True)
            t.close_block(2)
        elif name == "hr":
            t.open_block(2)
            t.add("-" * 40)
            t.close_block(2)
        elif name in ("ul", "ol"):
            t.open_block(2)
            outer = state["list"]
            state["list"] = [name, 0]
            _walk(child, t, state)
            state["list"] = outer
            t.close_block(2)
        elif name == "li":
            t.open_block(1)
            lst = state["list"]
            if lst and lst[0] == "ol":
                lst[1] += 1
                t.item = f"{lst[1]}. "
            else:
                t.item = " * "
            _walk(child, t, state)
            t.close_block(1)
        elif name == "a":
            href = child.get("href", "")
            before = len(t.inline)
            _walk(child, t, state)
            has_text = "".join(t.inline[before:]).strip() != ""
            if href and not href.startswith("#"):
                if href.startswith("mailto:"):
                    href = href[len("mailto:"):]
                t.add(f" [{href}]" if has_text else href)
        elif name == "img":
            alt, src = child.get("alt", ""), child.get("src", "")
            if src and not src.startswith("data:"):
                t.add(f"{alt} [{src}]" if alt else f"[{src}]")
            elif alt:
                t.add(alt)
        elif name in ("td", "th"):
            _walk(child, t, state)
            t.add(" ")
        elif name in _BLOCKS:
            t.open_block(1)
            _walk(child, t, state)
            t.close_block(1)
        else:
            _walk(child, t, state)


# ----------------------------------------------------------------------------- operations
async def html(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    items = inputs[0]
    op = _p(ctx, params, "operation", items, 0, "generateHtmlTemplate")
    if op == "convertToHtmlTable":
        return [_table(ctx, items, params)] if items else [[]]
    out: list[Item] = []
    for i, item in enumerate(items):
        if op == "generateHtmlTemplate":
            out.append(ctx.new_item({"html": _template(ctx, items, params, i, version)}, item, binary={}))
        elif op == "extractHtmlContent":
            out.extend(_extract(ctx, items, params, i, version))
        else:
            raise Unsupported(f"HTML operation '{op}'")
    return [out]


def _template(ctx: NodeContext, items: list[Item], params: dict, i: int, version: float) -> str:
    """utils/utilities.ts resolveExpressions: every `{{ … }}` replaced by String(value)."""
    raw = ctx.param(params, "html", items[i], i, "")
    if not isinstance(raw, str):
        return to_str(raw)
    texts = ctx.param(params, "__resolvable_texts", items[i], i, []) or []
    if not texts:
        return raw
    values = [to_str(v) for v in ctx.param(params, "__resolvables", items[i], i, [])]
    if version >= 1.3:
        it = iter(values)
        return re.sub(r"{{[\s\S]*?}}", lambda _m: next(it), raw)
    # Legacy: text.replace(resolvable, value) one after another, first occurrence only, with
    # JavaScript's `$` replacement patterns.
    for r, v in zip(texts, values):
        pos = raw.find(r)
        if pos >= 0:
            raw = raw[:pos] + _js_replacement(v, r, raw, pos) + raw[pos + len(r):]
    return raw


def _js_replacement(rep: str, matched: str, whole: str, pos: int) -> str:
    out, k = [], 0
    while k < len(rep):
        c = rep[k]
        if c == "$" and k + 1 < len(rep):
            n = rep[k + 1]
            if n == "$":
                out.append("$")
                k += 2
                continue
            if n == "&":
                out.append(matched)
                k += 2
                continue
            if n == "`":
                out.append(whole[:pos])
                k += 2
                continue
            if n == "'":
                out.append(whole[pos + len(matched):])
                k += 2
                continue
        out.append(c)
        k += 1
    return "".join(out)


def _extract(ctx: NodeContext, items: list[Item], params: dict, i: int, version: float) -> list[Item]:
    item = items[i]
    prop = _p(ctx, params, "dataPropertyName", items, i, "data")
    values = (_p(ctx, params, "extractionValues", items, i, {}) or {}).get("values") or []
    opts = _p(ctx, params, "options", items, i, {}) or {}
    source = _p(ctx, params, "sourceData", items, i, "json")
    if source == "json":
        value = item.json.get(prop, U) if version == 1 else lodash.get(item.json, prop)
        if value is U:
            raise JSError(f'No property named "{prop}" exists!')
        docs = value if isinstance(value, list) else [value]
    else:
        docs = [B.buffer_of(B.assert_binary(item, prop)).decode("utf-8", errors="replace")]
    out = []
    for doc in docs:
        soup = _soup(to_str(doc))
        new: dict[str, Any] = {}
        for vd in values:
            els = _select(soup, vd.get("cssSelector", ""))
            if vd.get("returnArray"):
                new[vd.get("key")] = [_get_value([el], vd, opts, version) for el in els]
            else:
                new[vd.get("key")] = _get_value(els, vd, opts, version)
        out.append(ctx.new_item(new, item, binary={}))
    return out


def _table(ctx: NodeContext, items: list[Item], params: dict) -> list[Item]:
    opts = _p(ctx, params, "options", items, 0, {}) or {}
    table_style = header_style = cell_style = ""
    if not opts.get("customStyling"):
        table_style = "style='border-spacing:0; font-family:helvetica,arial,sans-serif'"
        header_style = ("style='margin:0; padding:7px 20px 7px 0px; border-bottom:1px solid #eee; text-align:left; "
                        "color:#888; font-weight:normal'")
        cell_style = "style='margin:0; padding:7px 20px 7px 0px; border-bottom:1px solid #eee'"
    headers: list[str] = []
    for it in items:
        for k in it.json:
            if k not in headers:
                headers.append(k)
    cap = bool(opts.get("capitalize"))
    s = f"<table {table_style} {opts.get('tableAttributes') or ''}>"
    if opts.get("caption"):
        s += f"<caption>{to_str(opts['caption'])}</caption>"
    s += f"<thead {header_style} {opts.get('headerAttributes') or ''}><tr>"
    s += "".join(f"<th>{_cap(h) if cap else h}</th>" for h in headers)
    s += "</tr></thead><tbody>"
    for i, it in enumerate(items):
        row_attr = _p(ctx, params, "options.rowAttributes", items, i, "")
        cell_attr = _p(ctx, params, "options.cellAttributes", items, i, "")
        s += f"<tr  {row_attr}>"
        for h in headers:
            v = it.json.get(h, U)
            td = f"<td {cell_style} {cell_attr}>"
            if isinstance(v, bool):
                td += f"<input type=\"checkbox\" {'checked=\"checked\"' if v else ''}/>"
            else:
                td += _js_concat(v)
            s += td + "</td>"
        s += "</tr>"
    s += "</tbody></table>"
    return [ctx.new_item({"table": s}, items[0], binary={})]


def _js_concat(v: Any) -> str:
    """`string + value` in JavaScript."""
    if v is U:
        return "undefined"
    if v is None:
        return "null"
    if isinstance(v, dict):
        return "[object Object]"
    return to_str(v)


def _cap(header: str) -> str:
    """Html/utils.ts capitalizeHeader."""
    return " ".join(w[0].upper() + w[1:] for w in header.split("_") if w)
