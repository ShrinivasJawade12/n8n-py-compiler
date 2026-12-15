"""Binary data as n8n builds it (core `prepareBinaryData`, `fileTypeFromMimeType`, pretty-bytes,
iconv-lite, Node's lenient base64)."""
from __future__ import annotations

import base64
import codecs
import mimetypes
import posixpath
import re
from typing import Any, Optional

from .jsvalues import JSError, Unsupported

# The mime-types database entries n8n workflows meet most; Python's table fills in the rest.
_EXT_TO_MIME = {
    "txt": "text/plain", "csv": "text/csv", "json": "application/json", "html": "text/html", "htm": "text/html",
    "xml": "application/xml", "pdf": "application/pdf", "png": "image/png", "jpg": "image/jpeg", "jpeg": "image/jpeg",
    "gif": "image/gif", "webp": "image/webp", "svg": "image/svg+xml", "zip": "application/zip", "md": "text/markdown",
    "xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xls": "application/vnd.ms-excel",
    "ods": "application/vnd.oasis.opendocument.spreadsheet", "rtf": "application/rtf", "ics": "text/calendar",
    "mp3": "audio/mpeg", "wav": "audio/wav", "mp4": "video/mp4", "js": "application/javascript", "yaml": "text/yaml",
    "docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
}
_MIME_TO_EXT = {"text/plain": "txt", "application/json": "json", "text/csv": "csv", "text/html": "html", "application/pdf": "pdf",
                "image/jpeg": "jpg", "image/png": "png", "application/octet-stream": "bin", "application/xml": "xml",
                "text/xml": "xml", "text/markdown": "md", "text/calendar": "ics", "audio/mpeg": "mp3", "application/zip": "zip"}
_MAGIC = [(b"%PDF-", "application/pdf", "pdf"), (b"\x89PNG\r\n\x1a\n", "image/png", "png"), (b"\xff\xd8\xff", "image/jpeg", "jpg"),
          (b"GIF87a", "image/gif", "gif"), (b"GIF89a", "image/gif", "gif"), (b"PK\x03\x04", "application/zip", "zip"),
          (b"RIFF", "image/webp", "webp")]


def pretty_bytes(n: int) -> str:
    """npm pretty-bytes: SI units, 3 significant digits."""
    units = ["B", "kB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"]
    if n < 1:
        return f"{n} B"
    exp = 0
    while exp < len(units) - 1 and n >= 1000 ** (exp + 1):
        exp += 1
    value = float(f"{n / 1000 ** exp:.3g}")
    text = f"{value:.15g}"
    return f"{text} {units[exp]}"


def file_type(mime: str) -> Optional[str]:
    e = mime.split(";")[0].strip().lower()
    if e == "application/json":
        return "json"
    if e == "text/html":
        return "html"
    for prefix, kind in (("image/", "image"), ("audio/", "audio"), ("video/", "video")):
        if e.startswith(prefix):
            return kind
    if e.startswith("text/") or e == "application/javascript":
        return "text"
    if e == "application/pdf":
        return "pdf"
    return None


def _lookup(name: str) -> Optional[str]:
    ext = name.rsplit(".", 1)[-1].lower() if "." in name else name.lower()
    return _EXT_TO_MIME.get(ext) or mimetypes.guess_type("x." + ext)[0]


def _extension(mime: str) -> Optional[str]:
    e = mime.split(";")[0].strip().lower()
    if e in _MIME_TO_EXT:
        return _MIME_TO_EXT[e]
    guess = mimetypes.guess_extension(e)
    return guess[1:] if guess else None


def prepare(data: bytes, file_name: Optional[str] = None, mime: Optional[str] = None) -> dict[str, Any]:
    """core prepareBinaryData for an in-memory buffer (binary mode 'default')."""
    ext: Optional[str] = None
    if not mime and file_name:
        mime = _lookup(file_name)
    if not mime:
        for magic, m, x in _MAGIC:
            if data.startswith(magic):
                mime, ext = m, x
                break
    if not ext and mime:
        ext = _extension(mime)
    mime = mime or "text/plain"
    out: dict[str, Any] = {"mimeType": mime}
    kind = file_type(mime)
    if kind:
        out["fileType"] = kind
    if ext:
        out["fileExtension"] = ext
    out["data"] = base64.b64encode(data).decode()
    if file_name:
        d, base = posixpath.split(file_name)
        if d:
            out["directory"] = d
        out["fileName"] = base
        fx = posixpath.splitext(base)[1][1:]
        if fx:
            out["fileExtension"] = fx
    out["fileSize"] = pretty_bytes(len(data))
    return out


def node_base64(s: str) -> bytes:
    """Buffer.from(s, 'base64'): ignores characters outside the alphabet, accepts URL-safe
    characters, stops at padding, drops an incomplete final group."""
    clean = []
    for ch in s:
        if ch == "=":
            break
        if ch == "-":
            ch = "+"
        elif ch == "_":
            ch = "/"
        if ch.isascii() and (ch.isalnum() or ch in "+/"):
            clean.append(ch)
    text = "".join(clean)
    if len(text) % 4 == 1:
        text = text[:-1]
    return base64.b64decode(text + "=" * (-len(text) % 4))


def buffer_of(b: dict[str, Any]) -> bytes:
    return base64.b64decode(b.get("data", "") or "")


def codec(name: str) -> str:
    """An iconv-lite encoding name as a Python codec."""
    n = re.sub(r"[^0-9a-z]", "", (name or "utf8").lower())
    table = {"utf8": "utf-8", "utf16le": "utf-16-le", "ucs2": "utf-16-le", "utf16be": "utf-16-be", "utf16": "utf-16",
             "latin1": "latin-1", "binary": "latin-1", "iso88591": "latin-1", "ascii": "ascii", "utf32le": "utf-32-le",
             "utf32be": "utf-32-be", "cesu8": "utf-8"}
    if n in table:
        return table[n]
    m = re.fullmatch(r"(?:win|windows|cp)(\d+)", n)
    if m:
        return f"cp{m.group(1)}"
    try:
        return codecs.lookup(name).name
    except LookupError:
        raise Unsupported(f"encoding '{name}'") from None


def decode(data: bytes, encoding: str, strip_bom: bool = True) -> str:
    text = data.decode(codec(encoding), errors="replace")
    if strip_bom and text.startswith("﻿"):
        text = text[1:]
    return text


def encode(text: Any, encoding: Optional[str], add_bom: bool = False) -> bytes:
    from .jsvalues import to_str, truthy

    if not isinstance(text, str):
        text = to_str(text) if truthy(text) else ""  # iconv-lite: "" + (str || "")
    c = codec(encoding or "utf8")
    out = text.encode(c, errors="replace")
    if add_bom and c in ("utf-8", "utf-16-le", "utf-16-be"):
        out = {"utf-8": b"\xef\xbb\xbf", "utf-16-le": b"\xff\xfe", "utf-16-be": b"\xfe\xff"}[c] + out
    return out


def detect_encoding(data: bytes) -> str:
    """n8n guesses a missing encoding with the 'chardet' npm package. Valid UTF-8 (and so ASCII)
    gets the same text either way; for anything else the guess is not reproduced, so the run
    stops and asks for the Encoding option instead of guessing differently."""
    try:
        data.decode("utf-8")
        return "utf8"
    except UnicodeDecodeError:
        raise Unsupported(
            "the file is not UTF-8 and the node has no 'Encoding' option; n8n would guess the encoding "
            "(chardet). Set the encoding in the n8n workflow and compile again"
        ) from None


def assert_binary(item: Any, prop: str) -> dict[str, Any]:
    if not item.binary:
        raise JSError("No binary data exists on item!")
    b = item.binary.get(prop)
    if b is None:
        raise JSError(f"This operation expects the node's input data to contain a binary file '{prop}', but none was found [item 0]")
    return b
