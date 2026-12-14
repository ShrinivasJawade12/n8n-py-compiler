"""Service-API nodes against simulated APIs (httpx.MockTransport) and a fake SMTP server.
Checks the requests each node sends (URL, auth, body) and the items it outputs."""
import asyncio
import base64
import json
import sys
from pathlib import Path

import httpx

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import services  # noqa: E402


async def _trigger(ctx, inputs):
    return inputs


class API:
    """Routes (method, path-suffix) → response JSON; records requests."""

    def __init__(self, routes):
        self.routes, self.requests = routes, []

    def __call__(self, request: httpx.Request) -> httpx.Response:
        body = request.content
        try:
            parsed = json.loads(body) if body else None
        except ValueError:
            parsed = body
        self.requests.append({"method": request.method, "url": str(request.url), "headers": dict(request.headers), "body": parsed})
        for (method, frag), resp in self.routes.items():
            if request.method == method and frag in str(request.url):
                return resp if isinstance(resp, httpx.Response) else httpx.Response(200, json=resp)
        return httpx.Response(404, json={"error": "no route"})


def run(fn, params, version, items, api, cred_key, env, monkeypatch, type_="n8n-nodes-base.x"):
    for k, v in env.items():
        monkeypatch.setenv(f"{cred_key}_{k}", v)
    services._TOKENS.clear()

    async def node(ctx, inputs):
        return await fn(ctx, inputs, params, version)
    trig = NodeSpec("t", "Trigger", "t", 1, _trigger, ["main"], inputs=0)
    n = NodeSpec("n", "Node", type_, version, node, ["main"], credentials=[cred_key])
    wf = Workflow({"t": trig, "n": n}, [("t", 0, "n", 0)])
    return asyncio.run(Execution(wf, http=httpx.MockTransport(api)).run("t", items))


SHEET_META = {"sheets": [{"properties": {"sheetId": 0, "title": "Sheet1"}}, {"properties": {"sheetId": 77, "title": "Leads"}}]}
SHEET_VALUES = {"values": [["email", "name", "status"], ["a@x.io", "Ann", "new"], [], ["b@x.io", "Bob", "done"]]}
RL = lambda v, mode="list": {"__rl": True, "value": v, "mode": mode}  # noqa: E731


def test_sheets_read_with_filter_and_row_numbers(monkeypatch):
    api = API({("GET", "/values/"): SHEET_VALUES, ("GET", "/spreadsheets/doc1"): SHEET_META})
    params = {"documentId": RL("https://docs.google.com/spreadsheets/d/doc1/edit", "url"), "sheetName": RL(77),
              "filtersUI": {"values": [{"lookupColumn": "status", "lookupValue": "done"}]}}
    r = run(services.google_sheets, params, 4.5, [{}], api, "CRED_GS", {"ACCESSTOKEN": "tok"}, monkeypatch)
    assert r.error is None, r.error
    assert r.items("n") == [{"json": {"row_number": 4, "email": "b@x.io", "name": "Bob", "status": "done"}}]
    assert api.requests[0]["headers"]["authorization"] == "Bearer tok"
    assert "/values/'Leads'" in api.requests[1]["url"].replace("%27", "'")


def test_sheets_append_maps_columns_in_header_order(monkeypatch):
    api = API({("POST", ":append"): {"updates": {}}, ("GET", "/values/"): SHEET_VALUES, ("GET", "/spreadsheets/doc1"): SHEET_META})
    params = {"operation": "append", "documentId": RL("doc1"), "sheetName": RL("gid=0"),
              "columns": {"mappingMode": "defineBelow", "value": {"name": "Cy", "email": "c@x.io"}}}
    r = run(services.google_sheets, params, 4.5, [{}], api, "CRED_GS", {"ACCESSTOKEN": "tok"}, monkeypatch)
    assert r.error is None, r.error
    append = [q for q in api.requests if ":append" in q["url"]][0]
    assert append["body"] == {"values": [["c@x.io", "Cy", ""]]}
    assert "valueInputOption=USER_ENTERED" in append["url"]
    assert r.items("n") == [{"json": {"name": "Cy", "email": "c@x.io"}}]


def test_sheets_update_targets_matching_row(monkeypatch):
    api = API({("POST", "values:batchUpdate"): {}, ("GET", "/values/"): SHEET_VALUES, ("GET", "/spreadsheets/doc1"): SHEET_META})
    params = {"operation": "update", "documentId": RL("doc1"), "sheetName": RL("Sheet1", "name"),
              "columns": {"mappingMode": "defineBelow", "value": {"email": "b@x.io", "status": "paid"}, "matchingColumns": ["email"]}}
    r = run(services.google_sheets, params, 4.5, [{}], api, "CRED_GS", {"ACCESSTOKEN": "tok"}, monkeypatch)
    assert r.error is None, r.error
    upd = [q for q in api.requests if "batchUpdate" in q["url"]][0]["body"]
    assert upd["data"] == [{"range": "'Sheet1'!A4:C4", "values": [["b@x.io", "Bob", "paid"]]}]


def test_google_refresh_token_flow(monkeypatch):
    api = API({("POST", "oauth2.googleapis.com/token"): {"access_token": "fresh", "expires_in": 3600},
               ("GET", "/values/"): SHEET_VALUES, ("GET", "/spreadsheets/doc1"): SHEET_META})
    params = {"documentId": RL("doc1"), "sheetName": RL("gid=0")}
    r = run(services.google_sheets, params, 4.5, [{}], api, "CRED_GO", {"CLIENTID": "id", "CLIENTSECRET": "s", "REFRESHTOKEN": "rt"}, monkeypatch)
    assert r.error is None, r.error
    assert "refresh_token=rt" in api.requests[0]["body"].decode() if isinstance(api.requests[0]["body"], bytes) else True
    assert api.requests[1]["headers"]["authorization"] == "Bearer fresh"


def test_drive_download_exports_google_docs(monkeypatch):
    api = API({("GET", "/export"): httpx.Response(200, content=b"DOCX"),
               ("GET", "/files/f1"): {"id": "f1", "name": "Report", "mimeType": "application/vnd.google-apps.document"}})
    r = run(services.google_drive, {"operation": "download", "fileId": RL("f1", "id")}, 3, [{"k": 1}], api, "CRED_GD", {"ACCESSTOKEN": "t"}, monkeypatch)
    assert r.error is None, r.error
    item = r.outputs["n"][-1][0][0]
    assert item.json == {"k": 1}
    assert base64.b64decode(item.binary["data"]["data"]) == b"DOCX" and item.binary["data"]["fileName"] == "Report.docx"


def test_drive_upload_multipart(monkeypatch):
    api = API({("POST", "/upload/drive/v3/files"): {"id": "new", "name": "a.txt"}})
    item = {"json": {}, "binary": {"data": {"data": base64.b64encode(b"hello").decode(), "mimeType": "text/plain", "fileName": "a.txt"}}}
    r = run(services.google_drive, {"folderId": RL("fold", "id"), "name": ""}, 3, [item], api, "CRED_GD", {"ACCESSTOKEN": "t"}, monkeypatch)
    assert r.error is None, r.error
    raw = api.requests[0]["body"]
    raw = raw if isinstance(raw, bytes) else json.dumps(raw).encode()
    assert b'"parents": ["fold"]' in raw.replace(b'":["', b'": ["') and b"hello" in raw
    assert r.items("n") == [{"json": {"id": "new", "name": "a.txt"}, "binary": item["binary"]}]


def test_gmail_send_builds_mime_with_attribution(monkeypatch):
    api = API({("POST", "/messages/send"): {"id": "m1", "threadId": "t1", "labelIds": ["SENT"]}})
    params = {"sendTo": "a@x.io, b@x.io", "subject": "Hi", "message": "<b>Hello</b>"}
    r = run(services.gmail, params, 2.1, [{}], api, "CRED_GM", {"ACCESSTOKEN": "t"}, monkeypatch)
    assert r.error is None, r.error
    raw = base64.urlsafe_b64decode(api.requests[0]["body"]["raw"]).decode()
    assert "To: a@x.io, b@x.io" in raw and "Subject: Hi" in raw and "text/html" in raw and "sent automatically with" in raw
    assert r.items("n") == [{"json": {"id": "m1", "threadId": "t1", "labelIds": ["SENT"]}}]


def test_gmail_mark_as_read(monkeypatch):
    api = API({("POST", "/messages/m9/modify"): {"id": "m9"}})
    r = run(services.gmail, {"operation": "markAsRead", "messageId": "m9"}, 2.1, [{}], api, "CRED_GM", {"ACCESSTOKEN": "t"}, monkeypatch)
    assert r.error is None and api.requests[0]["body"] == {"removeLabelIds": ["UNREAD"]}


def test_telegram_send_message_with_attribution(monkeypatch):
    api = API({("POST", "/botBOT:1/sendMessage"): {"ok": True, "result": {"message_id": 5}}})
    r = run(services.telegram, {"chatId": "42", "text": "hi", "additionalFields": {}}, 1.2, [{}], api, "CRED_TG", {"ACCESSTOKEN": "BOT:1"}, monkeypatch)
    assert r.error is None, r.error
    body = api.requests[0]["body"]
    assert body["chat_id"] == "42" and body["text"].startswith("hi\n\n_This message was sent automatically") and body["parse_mode"] == "Markdown"
    assert r.items("n") == [{"json": {"ok": True, "result": {"message_id": 5}}}]


def test_telegram_v1_has_no_attribution_and_send_photo_binary(monkeypatch):
    api = API({("POST", "/sendMessage"): {"ok": True}, ("POST", "/sendPhoto"): {"ok": True}})
    r = run(services.telegram, {"chatId": "1", "text": "x"}, 1.0, [{}], api, "CRED_TG", {"ACCESSTOKEN": "B"}, monkeypatch)
    assert r.error is None and api.requests[0]["body"] == {"chat_id": "1", "text": "x"}
    img = {"json": {}, "binary": {"data": {"data": base64.b64encode(b"PNG").decode(), "mimeType": "image/png", "fileName": "p.png"}}}
    r = run(services.telegram, {"operation": "sendPhoto", "chatId": "1", "binaryData": True, "additionalFields": {"caption": "c"}},
            1.2, [img], api, "CRED_TG", {"ACCESSTOKEN": "B"}, monkeypatch)
    assert r.error is None, r.error
    assert b'name="photo"; filename="p.png"' in api.requests[1]["body"] if isinstance(api.requests[1]["body"], bytes) else False


def test_slack_post_message(monkeypatch):
    api = API({("POST", "chat.postMessage"): {"ok": True, "ts": "1.2", "channel": "C1"}})
    params = {"select": "channel", "channelId": RL("C1"), "text": "deploy done", "otherOptions": {"mrkdwn": False}}
    r = run(services.slack, params, 2.2, [{}], api, "CRED_SL", {"ACCESSTOKEN": "xoxb"}, monkeypatch)
    assert r.error is None, r.error
    body = api.requests[0]["body"]
    # Slack 2.1+: n8n appends a link to the workflow unless includeLinkToWorkflow is false.
    assert body["channel"] == "C1" and body["mrkdwn"] is False
    assert body["text"].startswith("deploy done\n_Automated with this <http://localhost:5678/workflow/")
    params["otherOptions"]["includeLinkToWorkflow"] = False
    run(services.slack, params, 2.2, [{}], api, "CRED_SL", {"ACCESSTOKEN": "xoxb"}, monkeypatch)
    assert api.requests[1]["body"]["text"] == "deploy done"
    assert api.requests[0]["headers"]["authorization"] == "Bearer xoxb"


def test_slack_error_response_fails(monkeypatch):
    api = API({("POST", "chat.postMessage"): {"ok": False, "error": "channel_not_found"}})
    r = run(services.slack, {"channel": "#x", "text": "t"}, 1, [{}], api, "CRED_SL", {"ACCESSTOKEN": "x"}, monkeypatch)
    assert r.error is not None and "channel_not_found" in str(r.error)


def test_email_send_via_smtp(monkeypatch):
    sent = {}

    class FakeSMTP:
        def __init__(self, host, port, timeout=60, context=None):
            sent["host"] = (host, port)

        def ehlo(self):
            return (250, b"ok")

        def has_extn(self, x):
            return False

        def login(self, u, p):
            sent["login"] = (u, p)

        def send_message(self, msg, to_addrs=None):
            sent["msg"], sent["to"] = msg, to_addrs
            return {}

        def quit(self):
            pass
    monkeypatch.setattr(services.smtplib, "SMTP_SSL", FakeSMTP)
    params = {"fromEmail": "me@x.io", "toEmail": "a@x.io", "subject": "S", "html": "<p>hi</p>", "options": {"appendAttribution": False}}
    r = run(services.email_send, params, 2.1, [{}], API({}), "CRED_SMTP",
            {"HOST": "smtp.x.io", "PORT": "465", "USER": "u", "PASSWORD": "p", "SECURE": "true"}, monkeypatch)
    assert r.error is None, r.error
    assert sent["host"] == ("smtp.x.io", 465) and sent["login"] == ("u", "p") and sent["to"] == ["a@x.io"]
    assert "<p>hi</p>" in sent["msg"].as_string()
    out = r.items("n")[0]["json"]
    assert out["accepted"] == ["a@x.io"] and out["envelope"] == {"from": "me@x.io", "to": ["a@x.io"]}
