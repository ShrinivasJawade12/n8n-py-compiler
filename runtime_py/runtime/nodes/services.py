"""Service-API nodes: Google Sheets, Google Drive, Gmail, Telegram, Send Email (SMTP), Slack.

Each node calls the service's public REST API (SMTP for Send Email) with httpx, using the
credential attached to the n8n node. Operations that are not implemented raise
`Unsupported` (and are reported at compile time where the operation is a constant).

Credentials (environment variables, see .env.example):
- Google OAuth2 (Sheets, Drive, Gmail): `<KEY>_ACCESSTOKEN`, or `<KEY>_CLIENTID`,
  `<KEY>_CLIENTSECRET` and `<KEY>_REFRESHTOKEN` to refresh tokens automatically.
  Google service accounts (`googleApi`): `<KEY>_ACCESSTOKEN`.
- Telegram: `<KEY>_ACCESSTOKEN` (bot token), optional `<KEY>_BASEURL`.
- SMTP: `<KEY>_HOST`, `<KEY>_PORT`, `<KEY>_USER`, `<KEY>_PASSWORD`, `<KEY>_SECURE` (true = TLS).
- Slack: `<KEY>_ACCESSTOKEN`.
"""
from __future__ import annotations

import asyncio
import base64
import re
import smtplib
import ssl
import time
import uuid
from email.message import EmailMessage
from email.utils import formataddr, make_msgid
from typing import Any, Optional

import httpx

from ..engine import NodeContext
from ..items import Item
from ..jsvalues import U, JSError, Unsupported, to_json_value, to_str, truthy

Outputs = list[list[Item]]


class ServiceError(JSError):
    def __init__(self, service: str, status: int, body: str) -> None:
        super().__init__(f"{service} API error {status}: {body[:500]}")
        self.status = status


def _client(ctx: NodeContext) -> httpx.AsyncClient:
    transport = ctx.ex.http
    if isinstance(transport, dict):  # tests inject per-node mock transports
        transport = transport.get(ctx.spec.id) or transport.get("*")
    return httpx.AsyncClient(transport=transport, follow_redirects=True, timeout=300)


def _rl(v: Any) -> Any:
    return v.get("value") if isinstance(v, dict) and "value" in v else v


def _rl_mode(v: Any) -> str:
    return v.get("mode", "id") if isinstance(v, dict) else "id"


def _cred(ctx: NodeContext) -> dict[str, str]:
    if not ctx.spec.credentials:
        raise JSError(f"'{ctx.spec.name}' has no credential attached")
    return ctx.credential(ctx.spec.credentials[0])


async def _check(service: str, r: httpx.Response) -> Any:
    if r.status_code >= 400:
        raise ServiceError(service, r.status_code, r.text)
    if not r.content:
        return {}
    try:
        return r.json()
    except ValueError:
        return r.text


def _binary(it: Item, prop: str) -> tuple[bytes, str, str]:
    b = (it.binary or {}).get(prop)
    if not b:
        raise JSError(f"This operation expects the node's input data to contain a binary file '{prop}', but none was found")
    return base64.b64decode(b.get("data", "")), b.get("mimeType", "application/octet-stream"), b.get("fileName", "file")


def _put_binary(it: Item, prop: str, data: bytes, mime: str, name: str) -> dict:
    out = dict(it.binary or {})
    ext = name.rsplit(".", 1)[-1] if "." in name else ""
    out[prop] = {"data": base64.b64encode(data).decode(), "mimeType": mime, "fileName": name, "fileExtension": ext,
                 "fileSize": f"{len(data) / 1024:.1f} kB"}
    return out


# ----------------------------------------------------------------------------- Google OAuth2

_TOKENS: dict[str, tuple[str, float]] = {}


async def google_token(ctx: NodeContext) -> str:
    key = ctx.spec.credentials[0] if ctx.spec.credentials else ""
    cred = _cred(ctx)
    if cred.get("accesstoken"):
        return cred["accesstoken"]
    if not all(cred.get(k) for k in ("clientid", "clientsecret", "refreshtoken")):
        raise JSError(f"Google credential {key}: set {key}_ACCESSTOKEN, or {key}_CLIENTID, {key}_CLIENTSECRET and {key}_REFRESHTOKEN")
    cached = _TOKENS.get(key)
    if cached and cached[1] > time.time() + 60:
        return cached[0]
    async with _client(ctx) as c:
        r = await c.post("https://oauth2.googleapis.com/token", data={
            "client_id": cred["clientid"], "client_secret": cred["clientsecret"],
            "refresh_token": cred["refreshtoken"], "grant_type": "refresh_token"})
    data = await _check("Google OAuth", r)
    _TOKENS[key] = (data["access_token"], time.time() + float(data.get("expires_in", 3600)))
    return data["access_token"]


async def _google(ctx: NodeContext, c: httpx.AsyncClient, method: str, url: str, service: str, **kw: Any) -> Any:
    headers = {"Authorization": f"Bearer {await google_token(ctx)}", **kw.pop("headers", {})}
    return await _check(service, await c.request(method, url, headers=headers, **kw))


# ----------------------------------------------------------------------------- Google Sheets

SHEETS = "https://sheets.googleapis.com/v4/spreadsheets"


def _doc_id(v: Any) -> str:
    s = to_str(_rl(v))
    m = re.search(r"/spreadsheets/d/([a-zA-Z0-9-_]+)", s)
    return m.group(1) if m else s


def _col(n: int) -> str:
    s = ""
    n += 1
    while n:
        n, r = divmod(n - 1, 26)
        s = chr(65 + r) + s
    return s


class Sheet:
    def __init__(self, ctx: NodeContext, c: httpx.AsyncClient, doc: str, sheet: Any) -> None:
        self.ctx, self.c, self.doc, self.sheet_rl = ctx, c, doc, sheet
        self.title = ""
        self.gid = 0

    async def resolve(self) -> None:
        meta = await _google(self.ctx, self.c, "GET", f"{SHEETS}/{self.doc}", "Google Sheets", params={"fields": "sheets.properties"})
        props = [s["properties"] for s in meta.get("sheets", [])]
        mode, value = _rl_mode(self.sheet_rl), to_str(_rl(self.sheet_rl))
        if mode == "url":
            m = re.search(r"gid=(\d+)", value)
            value, mode = (m.group(1) if m else "0"), "id"
        if mode == "name":
            p = next((p for p in props if p["title"] == value), None)
        else:
            gid = int(value.replace("gid=", "") or 0)
            p = next((p for p in props if p.get("sheetId", 0) == gid), None)
        if p is None:
            raise JSError(f"Sheet '{value}' not found in the spreadsheet")
        self.title, self.gid = p["title"], p.get("sheetId", 0)

    def a1(self, rng: str = "") -> str:
        t = "'" + self.title.replace("'", "''") + "'"
        return f"{t}!{rng}" if rng else t

    async def rows(self) -> list[list[Any]]:
        data = await _google(self.ctx, self.c, "GET", f"{SHEETS}/{self.doc}/values/{self.a1()}", "Google Sheets",
                             params={"valueRenderOption": "UNFORMATTED_VALUE", "dateTimeRenderOption": "FORMATTED_STRING"})
        return data.get("values", [])


def _row_objects(values: list[list[Any]], header_row: int = 1, first_data: int = 2) -> tuple[list[str], list[dict[str, Any]]]:
    header = [to_str(h) for h in (values[header_row - 1] if len(values) >= header_row else [])]
    out = []
    for n, row in enumerate(values[first_data - 1:], start=first_data):
        if not any(v not in ("", None) for v in row):
            continue
        obj: dict[str, Any] = {"row_number": n}
        for i, h in enumerate(header):
            if h:
                obj[h] = row[i] if i < len(row) else ""
        out.append(obj)
    return header, out


def _mapped(ctx: NodeContext, params: dict, it: Item, i: int, header: list[str]) -> dict[str, Any]:
    cols = params.get("columns") or {}
    mode = ctx.resolve(cols.get("mappingMode", "defineBelow"), it, i)
    if mode == "autoMapInputData":
        return {k: v for k, v in it.json.items() if not header or k in header}
    if mode != "defineBelow":
        raise Unsupported(f"Google Sheets column mapping '{mode}'")
    return {k: to_json_value(ctx.resolve(v, it, i)) for k, v in (cols.get("value") or {}).items()}


def _cell(v: Any) -> Any:
    if v is None or v is U:
        return ""
    return v if isinstance(v, (int, float, str, bool)) else to_str(v)


async def google_sheets(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    items = inputs[0]
    async with _client(ctx) as c:
        for i, it in enumerate(items):
            resource = ctx.param(params, "resource", it, i, "sheet")
            op = ctx.param(params, "operation", it, i, "read")
            if resource != "sheet":
                raise Unsupported(f"Google Sheets resource '{resource}'")
            sheet = Sheet(ctx, c, _doc_id(ctx.param(params, "documentId", it, i, "")), ctx.param(params, "sheetName", it, i, "gid=0"))
            await sheet.resolve()
            opts = params.get("options") or {}
            if op == "read":
                header, rows = _row_objects(await sheet.rows())
                filters = ctx.param(params, "filtersUI.values", it, i, []) or []
                combine = ctx.param(params, "combineFilters", it, i, "OR")
                if filters:
                    tests = [lambda r, f=f: to_str(r.get(to_str(f.get("lookupColumn")), "")) == to_str(f.get("lookupValue", "")) for f in filters]
                    rows = [r for r in rows if (all(t(r) for t in tests) if combine == "AND" else any(t(r) for t in tests))]
                    if truthy(ctx.resolve(opts.get("returnFirstMatch", False), it, i)):
                        rows = rows[:1]
                out.extend(ctx.new_item(r, it) for r in rows)
                continue
            fmt = to_str(ctx.resolve(opts.get("cellFormat", "USER_ENTERED"), it, i))
            if op in ("append", "update", "appendOrUpdate"):
                values = await sheet.rows()
                header = [to_str(h) for h in (values[0] if values else [])]
                data = _mapped(ctx, params, it, i, header)
                if not header:
                    header = list(data)
                    await _google(ctx, c, "PUT", f"{SHEETS}/{sheet.doc}/values/{sheet.a1('A1')}", "Google Sheets",
                                  params={"valueInputOption": fmt}, json={"values": [header]})
                    values = [header]
                match_cols = ctx.param(params, "columns.matchingColumns", it, i, None) or (
                    [ctx.param(params, "columnToMatchOn", it, i)] if ctx.param(params, "columnToMatchOn", it, i) else [])
                targets: list[int] = []
                if op != "append":
                    if not match_cols:
                        raise JSError("Google Sheets: no column to match on")
                    key = to_str(match_cols[0])
                    want = to_str(data.get(key, ctx.param(params, "valueToMatchOn", it, i, "")))
                    kidx = header.index(key) if key in header else -1
                    targets = [n for n, row in enumerate(values[1:], start=2)
                               if kidx >= 0 and kidx < len(row) and to_str(row[kidx]) == want]
                if op == "update" and not targets:
                    out.append(ctx.new_item(data, it))  # n8n: nothing to update; the item passes through
                    continue
                if targets:
                    updates = []
                    for n in targets:
                        row = list(values[n - 1]) + [""] * (len(header) - len(values[n - 1]))
                        for k, v in data.items():
                            if k in header:
                                row[header.index(k)] = _cell(v)
                        updates.append({"range": sheet.a1(f"A{n}:{_col(len(header) - 1)}{n}"), "values": [row[:len(header)]]})
                    await _google(ctx, c, "POST", f"{SHEETS}/{sheet.doc}/values:batchUpdate", "Google Sheets",
                                  json={"valueInputOption": fmt, "data": updates})
                else:
                    row = [_cell(data.get(h, "")) for h in header]
                    await _google(ctx, c, "POST", f"{SHEETS}/{sheet.doc}/values/{sheet.a1()}:append", "Google Sheets",
                                  params={"valueInputOption": fmt, "insertDataOption": "INSERT_ROWS"}, json={"values": [row]})
                out.append(ctx.new_item(data, it))
            elif op == "delete":
                what = ctx.param(params, "toDelete", it, i, "rows")
                start = int(ctx.param(params, "startIndex", it, i, 2))
                count = int(ctx.param(params, "numberToDelete", it, i, 1))
                dim = "ROWS" if what == "rows" else "COLUMNS"
                if what != "rows":
                    start = start if isinstance(start, int) else 1
                await _google(ctx, c, "POST", f"{SHEETS}/{sheet.doc}:batchUpdate", "Google Sheets", json={"requests": [{"deleteDimension": {
                    "range": {"sheetId": sheet.gid, "dimension": dim, "startIndex": start - 1, "endIndex": start - 1 + count}}}]})
                out.append(ctx.new_item({"success": True}, it))
            elif op == "clear":
                await _google(ctx, c, "POST", f"{SHEETS}/{sheet.doc}/values/{sheet.a1()}:clear", "Google Sheets", json={})
                out.append(ctx.new_item({"success": True}, it))
            else:
                raise Unsupported(f"Google Sheets operation '{op}'")
    return [out]


# ----------------------------------------------------------------------------- Google Drive

DRIVE = "https://www.googleapis.com/drive/v3/files"
FIELDS = "id,name,mimeType,webViewLink,webContentLink,parents,kind"
EXPORT = {"application/vnd.google-apps.document": ("application/vnd.openxmlformats-officedocument.wordprocessingml.document", "docx"),
          "application/vnd.google-apps.spreadsheet": ("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "xlsx"),
          "application/vnd.google-apps.presentation": ("application/vnd.openxmlformats-officedocument.presentationml.presentation", "pptx"),
          "application/vnd.google-apps.drawing": ("image/jpeg", "jpg")}


def _file_id(v: Any) -> str:
    s = to_str(_rl(v))
    m = re.search(r"/d/([a-zA-Z0-9-_]+)", s) or re.search(r"[?&]id=([a-zA-Z0-9-_]+)", s)
    return m.group(1) if m else s


def _parent(ctx: NodeContext, params: dict, it: Item, i: int) -> Optional[str]:
    folder = to_str(_rl(ctx.param(params, "folderId", it, i, "")) or "")
    drive = to_str(_rl(ctx.param(params, "driveId", it, i, "")) or "")
    return folder or (drive if drive and drive != "My Drive" else None)


async def _upload(ctx: NodeContext, c: httpx.AsyncClient, meta: dict, data: bytes, mime: str) -> Any:
    boundary = uuid.uuid4().hex
    body = (f"--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n".encode() + httpx.Response(200, json=meta).content
            + f"\r\n--{boundary}\r\nContent-Type: {mime}\r\n\r\n".encode() + data + f"\r\n--{boundary}--".encode())
    return await _google(ctx, c, "POST", "https://www.googleapis.com/upload/drive/v3/files", "Google Drive",
                         params={"uploadType": "multipart", "supportsAllDrives": "true", "fields": FIELDS},
                         headers={"Content-Type": f"multipart/related; boundary={boundary}"}, content=body)


async def google_drive(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    async with _client(ctx) as c:
        for i, it in enumerate(inputs[0]):
            resource = ctx.param(params, "resource", it, i, "file")
            op = ctx.param(params, "operation", it, i, {"file": "upload", "folder": "create", "fileFolder": "search"}.get(resource, ""))
            opts = params.get("options") or {}
            q = {"supportsAllDrives": "true"}
            if resource == "file" and op == "upload":
                data, mime, fname = _binary(it, to_str(ctx.param(params, "inputDataFieldName", it, i, "data")))
                meta: dict[str, Any] = {"name": to_str(ctx.param(params, "name", it, i, "") or fname)}
                if p := _parent(ctx, params, it, i):
                    meta["parents"] = [p]
                out.append(ctx.new_item(await _upload(ctx, c, meta, data, mime), it))
            elif resource == "file" and op == "createFromText":
                meta = {"name": to_str(ctx.param(params, "name", it, i, "Untitled"))}
                if p := _parent(ctx, params, it, i):
                    meta["parents"] = [p]
                if truthy(ctx.resolve(opts.get("convertToGoogleDocument", False), it, i)):
                    meta["mimeType"] = "application/vnd.google-apps.document"
                out.append(ctx.new_item(await _upload(ctx, c, meta, to_str(ctx.param(params, "content", it, i, "")).encode(), "text/plain"), it))
            elif resource == "file" and op == "download":
                fid = _file_id(ctx.param(params, "fileId", it, i, ""))
                meta = await _google(ctx, c, "GET", f"{DRIVE}/{fid}", "Google Drive", params={**q, "fields": "id,name,mimeType"})
                mime, name = meta.get("mimeType", ""), meta.get("name", "file")
                if mime in EXPORT:
                    mime, ext = EXPORT[mime]
                    r = await c.get(f"{DRIVE}/{fid}/export", params={"mimeType": mime},
                                    headers={"Authorization": f"Bearer {await google_token(ctx)}"})
                    name = f"{name}.{ext}"
                else:
                    r = await c.get(f"{DRIVE}/{fid}", params={**q, "alt": "media"}, headers={"Authorization": f"Bearer {await google_token(ctx)}"})
                if r.status_code >= 400:
                    raise ServiceError("Google Drive", r.status_code, r.text)
                prop = to_str(ctx.resolve(opts.get("binaryPropertyName", "data"), it, i))
                name = to_str(ctx.resolve(opts.get("fileName", name), it, i))
                out.append(Item(dict(it.json), _put_binary(it, prop, r.content, mime, name), ctx.spec.name, it))
            elif resource == "file" and op == "deleteFile":
                fid = _file_id(ctx.param(params, "fileId", it, i, ""))
                await _google(ctx, c, "DELETE", f"{DRIVE}/{fid}", "Google Drive", params=q)
                out.append(ctx.new_item({"fileId": fid, "success": True}, it))
            elif resource == "file" and op == "copy":
                fid = _file_id(ctx.param(params, "fileId", it, i, ""))
                meta = {}
                if name := ctx.param(params, "name", it, i, ""):
                    meta["name"] = to_str(name)
                if p := _parent(ctx, params, it, i):
                    meta["parents"] = [p]
                out.append(ctx.new_item(await _google(ctx, c, "POST", f"{DRIVE}/{fid}/copy", "Google Drive",
                                                       params={**q, "fields": FIELDS}, json=meta), it))
            elif resource == "file" and op == "move":
                fid = _file_id(ctx.param(params, "fileId", it, i, ""))
                cur = await _google(ctx, c, "GET", f"{DRIVE}/{fid}", "Google Drive", params={**q, "fields": "parents"})
                out.append(ctx.new_item(await _google(ctx, c, "PATCH", f"{DRIVE}/{fid}", "Google Drive", params={
                    **q, "addParents": _parent(ctx, params, it, i) or "", "removeParents": ",".join(cur.get("parents", [])),
                    "fields": FIELDS}, json={}), it))
            elif resource == "file" and op == "share":
                fid = _file_id(ctx.param(params, "fileId", it, i, ""))
                perm = to_json_value(ctx.param(params, "permissionsUi.permissionsValues", it, i, {}) or {})
                out.append(ctx.new_item(await _google(ctx, c, "POST", f"{DRIVE}/{fid}/permissions", "Google Drive", params=q, json=perm), it))
            elif resource == "folder" and op == "create":
                meta = {"name": to_str(ctx.param(params, "name", it, i, "Untitled")), "mimeType": "application/vnd.google-apps.folder"}
                if p := _parent(ctx, params, it, i):
                    meta["parents"] = [p]
                out.append(ctx.new_item(await _google(ctx, c, "POST", DRIVE, "Google Drive", params={**q, "fields": FIELDS}, json=meta), it))
            else:
                raise Unsupported(f"Google Drive {resource}/{op}")
    return [out]


# ----------------------------------------------------------------------------- Gmail

GMAIL = "https://gmail.googleapis.com/gmail/v1/users/me"
_ATTR_HTML = ('<br><br>---<br><em>This email was sent automatically with <a href="https://n8n.io/?utm_source=n8n-internal'
              '&utm_medium=powered_by" target="_blank">n8n</a></em>')
_ATTR_TEXT = "\n\n---\nThis email was sent automatically with n8n\nhttps://n8n.io"


def _addresses(v: Any) -> list[str]:
    if isinstance(v, list):
        return [to_str(x) for x in v]
    return [a.strip() for a in to_str(v or "").split(",") if a.strip()]


def _mime(ctx: NodeContext, it: Item, i: int, params: dict, version: float, to: list[str], subject: str,
          headers: Optional[dict] = None) -> EmailMessage:
    opts = params.get("options") or {}
    r = lambda k, d=None: ctx.resolve(opts.get(k, d), it, i)  # noqa: E731
    fmt = ctx.param(params, "emailType", it, i, "html" if version >= 2.1 else "text")
    body = to_str(ctx.param(params, "message", it, i, ""))
    if version >= 2.1 and truthy(r("appendAttribution", True)):
        body += _ATTR_HTML if fmt == "html" else _ATTR_TEXT
    msg = EmailMessage()
    if to:
        msg["To"] = ", ".join(to)
    msg["Subject"] = subject
    if r("senderName"):
        msg["From"] = formataddr((to_str(r("senderName")), "me"))
    for k, h in (("ccList", "Cc"), ("bccList", "Bcc")):
        if r(k):
            msg[h] = ", ".join(_addresses(r(k)))
    if r("replyTo"):
        msg["Reply-To"] = to_str(r("replyTo"))
    for k, v in (headers or {}).items():
        msg[k] = v
    if fmt == "html":
        msg.set_content("This message requires an HTML-capable email client.")
        msg.add_alternative(body, subtype="html")
    else:
        msg.set_content(body)
    for a in ((r("attachmentsUi", {}) or {}).get("attachmentsBinary") or []):
        for prop in to_str(a.get("property", "")).split(","):
            data, mime, name = _binary(it, prop.strip())
            main, _, sub = mime.partition("/")
            msg.add_attachment(data, maintype=main or "application", subtype=sub or "octet-stream", filename=name)
    return msg


def _raw(msg: EmailMessage) -> str:
    return base64.urlsafe_b64encode(msg.as_bytes()).decode()


async def gmail(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    async with _client(ctx) as c:
        for i, it in enumerate(inputs[0]):
            resource = ctx.param(params, "resource", it, i, "message")
            op = ctx.param(params, "operation", it, i, {"message": "send", "label": "create"}.get(resource, ""))
            p = lambda k, d=None: ctx.param(params, k, it, i, d)  # noqa: E731
            if resource == "message" and op == "send":
                msg = _mime(ctx, it, i, params, version, _addresses(p("sendTo", "")), to_str(p("subject", "")))
                out.append(ctx.new_item(await _google(ctx, c, "POST", f"{GMAIL}/messages/send", "Gmail", json={"raw": _raw(msg)}), it))
            elif resource == "message" and op == "reply":
                mid = to_str(p("messageId", ""))
                orig = await _google(ctx, c, "GET", f"{GMAIL}/messages/{mid}", "Gmail",
                                     params={"format": "metadata", "metadataHeaders": ["From", "Subject", "Message-ID", "Reply-To"]})
                h = {x["name"].lower(): x["value"] for x in (orig.get("payload") or {}).get("headers", [])}
                subject = h.get("subject", "")
                if not subject.lower().startswith("re:"):
                    subject = "Re: " + subject
                extra = {"In-Reply-To": h.get("message-id", ""), "References": h.get("message-id", "")}
                msg = _mime(ctx, it, i, params, version, [h.get("reply-to") or h.get("from", "")], subject, extra)
                out.append(ctx.new_item(await _google(ctx, c, "POST", f"{GMAIL}/messages/send", "Gmail",
                                                      json={"raw": _raw(msg), "threadId": orig.get("threadId")}), it))
            elif resource in ("message", "thread") and op in ("addLabels", "removeLabels", "markAsRead", "markAsUnread"):
                rid = to_str(p("messageId" if resource == "message" else "threadId", ""))
                labels = _addresses(p("labelIds", []))
                body = {"addLabels": {"addLabelIds": labels}, "removeLabels": {"removeLabelIds": labels},
                        "markAsRead": {"removeLabelIds": ["UNREAD"]}, "markAsUnread": {"addLabelIds": ["UNREAD"]}}[op]
                coll = "messages" if resource == "message" else "threads"
                out.append(ctx.new_item(await _google(ctx, c, "POST", f"{GMAIL}/{coll}/{rid}/modify", "Gmail", json=body), it))
            elif resource in ("message", "thread") and op == "delete":
                rid = to_str(p("messageId" if resource == "message" else "threadId", ""))
                await _google(ctx, c, "DELETE", f"{GMAIL}/{'messages' if resource == 'message' else 'threads'}/{rid}", "Gmail")
                out.append(ctx.new_item({"success": True}, it))
            elif resource == "label" and op == "create":
                opts = to_json_value(p("options", {}) or {})
                body = {"name": to_str(p("name", "")), "labelListVisibility": opts.get("labelListVisibility", "labelShow"),
                        "messageListVisibility": opts.get("messageListVisibility", "show")}
                out.append(ctx.new_item(await _google(ctx, c, "POST", f"{GMAIL}/labels", "Gmail", json=body), it))
            else:
                raise Unsupported(f"Gmail {resource}/{op}")
    return [out]


# ----------------------------------------------------------------------------- Telegram

_TG_ATTR = "\n\n_This message was sent automatically with _[n8n](https://n8n.io/?utm_source=n8n-internal&utm_medium=powered_by)"
_TG_MEDIA = {"sendPhoto": "photo", "sendVideo": "video", "sendAudio": "audio", "sendDocument": "document",
             "sendAnimation": "animation", "sendSticker": "sticker"}


async def telegram(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    cred = _cred(ctx)
    base = (cred.get("baseurl") or "https://api.telegram.org").rstrip("/")
    api = f"{base}/bot{cred.get('accesstoken', '')}"
    async with _client(ctx) as c:
        for i, it in enumerate(inputs[0]):
            resource = ctx.param(params, "resource", it, i, "message")
            op = ctx.param(params, "operation", it, i, {"message": "sendMessage", "file": "get", "chat": "get"}.get(resource, ""))
            add = to_json_value(ctx.param(params, "additionalFields", it, i, {}) or {})
            chat = to_str(ctx.param(params, "chatId", it, i, ""))
            if resource == "message" and op == "sendMessage":
                text = to_str(ctx.param(params, "text", it, i, ""))
                if version >= 1.1 and add.pop("appendAttribution", True):
                    text += _TG_ATTR
                    add.setdefault("parse_mode", "Markdown")
                add.pop("appendAttribution", None)
                body = {"chat_id": chat, "text": text, **_tg_fields(add)}
                r = await c.post(f"{api}/sendMessage", json=body)
            elif resource == "message" and op in _TG_MEDIA:
                field = _TG_MEDIA[op]
                add.pop("appendAttribution", None)
                fields = {"chat_id": chat, **{k: (v if isinstance(v, str) else httpx.Response(200, json=v).text) for k, v in _tg_fields(add).items()}}
                if truthy(ctx.param(params, "binaryData", it, i, False)):
                    data, mime, name = _binary(it, to_str(ctx.param(params, "binaryPropertyName", it, i, "data")))
                    name = to_str(add.get("fileName") or name)
                    fields.pop("fileName", None)
                    r = await c.post(f"{api}/{op}", data=fields, files={field: (name, data, mime)})
                else:
                    fields[field] = to_str(ctx.param(params, "file", it, i, ""))
                    r = await c.post(f"{api}/{op}", data=fields)
            elif resource == "message" and op == "sendChatAction":
                r = await c.post(f"{api}/sendChatAction", json={"chat_id": chat, "action": to_str(ctx.param(params, "action", it, i, "typing"))})
            elif resource == "message" and op == "deleteMessage":
                r = await c.post(f"{api}/deleteMessage", json={"chat_id": chat, "message_id": ctx.param(params, "messageId", it, i, "")})
            elif resource == "message" and op == "editMessageText":
                body = {"chat_id": chat, "message_id": ctx.param(params, "messageId", it, i, ""),
                        "text": to_str(ctx.param(params, "text", it, i, "")), **_tg_fields(add)}
                r = await c.post(f"{api}/editMessageText", json=body)
            elif resource == "file" and op == "get":
                fid = to_str(ctx.param(params, "fileId", it, i, ""))
                meta = await _check("Telegram", await c.post(f"{api}/getFile", json={"file_id": fid}))
                if not truthy(ctx.param(params, "download", it, i, True)):
                    out.append(ctx.new_item(meta, it))
                    continue
                path = meta["result"]["file_path"]
                f = await c.get(f"{base}/file/bot{cred.get('accesstoken', '')}/{path}")
                if f.status_code >= 400:
                    raise ServiceError("Telegram", f.status_code, f.text)
                mime = to_str(ctx.param(params, "additionalFields.mimeType", it, i, "") or f.headers.get("content-type", "application/octet-stream"))
                out.append(Item(meta, _put_binary(it, "data", f.content, mime, path.rsplit("/", 1)[-1]), ctx.spec.name, it))
                continue
            elif resource == "chat" and op == "get":
                r = await c.post(f"{api}/getChat", json={"chat_id": chat})
            else:
                raise Unsupported(f"Telegram {resource}/{op}")
            out.append(ctx.new_item(await _check("Telegram", r), it))
    return [out]


def _tg_fields(add: dict) -> dict:
    out = {}
    for k, v in add.items():
        if k in ("disable_notification", "disable_web_page_preview", "parse_mode", "reply_to_message_id", "message_thread_id",
                 "caption", "duration", "width", "height", "title", "performer", "fileName"):
            out[k] = v
        elif k == "replyMarkup":
            continue
        else:
            raise Unsupported(f"Telegram additional field '{k}'")
    return out


# ----------------------------------------------------------------------------- Send Email (SMTP)


async def email_send(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    cred = _cred(ctx)
    for i, it in enumerate(inputs[0]):
        op = ctx.param(params, "operation", it, i, "send")
        if op != "send":
            raise Unsupported(f"Send Email operation '{op}'")
        opts = params.get("options") or {}
        r = lambda k, d=None: ctx.resolve(opts.get(k, d), it, i)  # noqa: E731
        msg = EmailMessage()
        sender = to_str(ctx.param(params, "fromEmail", it, i, ""))
        to = _addresses(ctx.param(params, "toEmail", it, i, ""))
        msg["From"], msg["To"], msg["Subject"] = sender, ", ".join(to), to_str(ctx.param(params, "subject", it, i, ""))
        msg["Message-ID"] = make_msgid()
        cc, bcc = _addresses(r("ccEmail", "") if version >= 2 else ctx.param(params, "ccEmail", it, i, "")), \
            _addresses(r("bccEmail", "") if version >= 2 else ctx.param(params, "bccEmail", it, i, ""))
        if cc:
            msg["Cc"] = ", ".join(cc)
        if r("replyTo"):
            msg["Reply-To"] = to_str(r("replyTo"))
        if version >= 2:
            fmt = ctx.param(params, "emailFormat", it, i, "html" if version >= 2.1 else "text")
            text = to_str(ctx.param(params, "text", it, i, "")) if fmt in ("text", "both") else ""
            html = to_str(ctx.param(params, "html", it, i, "")) if fmt in ("html", "both") else ""
            if version >= 2.1 and truthy(r("appendAttribution", True)):
                html = html + _ATTR_HTML if html else html
                text = text + _ATTR_TEXT if text else text
        else:
            text, html = to_str(ctx.param(params, "text", it, i, "")), to_str(ctx.param(params, "html", it, i, ""))
        msg.set_content(text or " ")
        if html:
            msg.add_alternative(html, subtype="html")
        for prop in to_str(r("attachments", "") or "").split(","):
            if prop.strip():
                data, mime, name = _binary(it, prop.strip())
                main, _, sub = mime.partition("/")
                msg.add_attachment(data, maintype=main or "application", subtype=sub or "octet-stream", filename=name)
        insecure = truthy(r("allowUnauthorizedCerts", False))
        response = await asyncio.to_thread(_smtp_send, cred, msg, insecure, to + cc + bcc)
        out.append(ctx.new_item({"accepted": to + cc + bcc, "rejected": [], "envelope": {"from": sender, "to": to + cc + bcc},
                                 "messageId": msg["Message-ID"], "response": response}, it))
    return [out]


def _smtp_send(cred: dict, msg: EmailMessage, insecure: bool, rcpt: list[str]) -> str:
    host, port = cred.get("host", "localhost"), int(cred.get("port") or 465)
    secure = to_str(cred.get("secure", "true")).lower() in ("1", "true", "yes")
    tls = ssl.create_default_context()
    if insecure:
        tls.check_hostname, tls.verify_mode = False, ssl.CERT_NONE
    smtp = smtplib.SMTP_SSL(host, port, context=tls, timeout=60) if secure else smtplib.SMTP(host, port, timeout=60)
    try:
        smtp.ehlo()
        if not secure and smtp.has_extn("starttls"):
            smtp.starttls(context=tls)
            smtp.ehlo()
        if cred.get("user"):
            smtp.login(cred["user"], cred.get("password", ""))
        refused = smtp.send_message(msg, to_addrs=rcpt)
        if refused:
            raise JSError(f"SMTP server refused recipients: {sorted(refused)}")
        return "250 Message accepted"
    finally:
        smtp.quit()


# ----------------------------------------------------------------------------- Slack


def _slack_attribution(ctx: NodeContext) -> str:
    """n8n appends a link to the workflow in the n8n instance. After migration there is no
    instance; the base URL and id come from N8N_BASE_URL / N8N_WORKFLOW_ID (n8n defaults)."""
    import os
    from urllib.parse import quote

    base = os.environ.get("N8N_BASE_URL", "http://localhost:5678/")
    base = base if base.endswith("/") else base + "/"
    wid = os.environ.get("N8N_WORKFLOW_ID", ctx.ex.workflow.meta.get("id", "") if hasattr(ctx.ex.workflow, "meta") else "")
    return (f"_Automated with this <{base}workflow/{wid}?utm_source=n8n-internal&utm_medium=powered_by&utm_campaign="
            f"{quote('n8n-nodes-base.slack', safe='')}|n8n workflow>_")


async def slack(ctx: NodeContext, inputs: Outputs, params: dict, version: float) -> Outputs:
    out: list[Item] = []
    cred = _cred(ctx)
    headers = {"Authorization": f"Bearer {cred.get('accesstoken', '')}", "Content-Type": "application/json; charset=utf-8"}
    async with _client(ctx) as c:
        for i, it in enumerate(inputs[0]):
            resource = ctx.param(params, "resource", it, i, "message")
            op = ctx.param(params, "operation", it, i, "post")
            if resource != "message" or op != "post":
                raise Unsupported(f"Slack {resource}/{op}")
            if version >= 2:
                target = ctx.param(params, "select", it, i, "channel")
                channel = to_str(_rl(ctx.param(params, "channelId" if target == "channel" else "user", it, i, "")))
                mtype = ctx.param(params, "messageType", it, i, "text")
                if mtype != "text":
                    raise Unsupported(f"Slack message type '{mtype}'")
            else:
                channel = to_str(ctx.param(params, "channel", it, i, ""))
            other = to_json_value(ctx.param(params, "otherOptions", it, i, {}) or {})
            text = to_str(ctx.param(params, "text", it, i, ""))
            if version >= 2 and other.pop("includeLinkToWorkflow", version >= 2.1):
                text += "\n" + _slack_attribution(ctx)
            body: dict[str, Any] = {"channel": channel, "text": text}
            for k in ("unfurl_links", "unfurl_media", "mrkdwn", "thread_ts", "link_names"):
                if k in other:
                    body[k] = other[k]
            if "thread_ts" in other and isinstance(other["thread_ts"], dict):
                body["thread_ts"] = ((other["thread_ts"].get("replyValues") or {}).get("thread_ts"))
            if "sendAsUser" in other:
                body["username"] = other["sendAsUser"]
            data = await _check("Slack", await c.post("https://slack.com/api/chat.postMessage", json=body, headers=headers))
            if isinstance(data, dict) and data.get("ok") is False:
                raise JSError(f"Slack error response: {data.get('error')}")
            out.append(ctx.new_item(data, it))
    return [out]
