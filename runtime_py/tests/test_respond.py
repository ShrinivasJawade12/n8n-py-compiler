"""Respond to Webhook + Webhook "Using 'Respond to Webhook' Node", against n8n 2.50.11
(RespondToWebhook.node.ts, cli/src/webhooks/webhook-helpers.ts)."""
import asyncio
import base64
import sys
from pathlib import Path

import httpx

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.jsvalues import JSError  # noqa: E402
from runtime.nodes import flow  # noqa: E402
from runtime.webhook_server import build_app  # noqa: E402

WEBHOOK = "n8n-nodes-base.webhook"
RESPOND = "n8n-nodes-base.respondToWebhook"


def respond(id_, params, version=1.1, outputs=("main",)):
    async def run(ctx, inputs):
        return await flow.respond_to_webhook(ctx, inputs, params, version)
    return NodeSpec(id_, id_, RESPOND, version, run, list(outputs))


def fn(id_, body, outputs=("main",)):
    async def run(ctx, inputs):
        return await body(ctx, inputs)
    return NodeSpec(id_, id_, "n8n-nodes-base.code", 2, run, list(outputs))


async def trig(ctx, inputs):
    return inputs


def app_for(nodes, edges, response_code=200):
    w = NodeSpec("w", "Webhook", WEBHOOK, 2, trig, ["main"], inputs=0)
    wf = Workflow({"w": w, **{n.id: n for n in nodes}}, edges)
    hook = {"node": "w", "path": "p", "method": "POST", "response_mode": "responseNode", "response_code": response_code}
    return build_app(wf, [hook]), wf


def post(app, body=None):
    async def go():
        async with httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://t") as c:
            return await c.post("/webhook/p", json=body or {"a": 1})
    return asyncio.run(go())


def test_first_item_answers_before_the_workflow_finishes():
    done = []

    async def slow(ctx, inputs):
        await asyncio.sleep(0.2)
        done.append(True)
        return [inputs[0]]
    r = respond("r", {"options": {"responseHeaders": {"entries": [{"name": "X-Trace", "value": 7}]}, "responseCode": 201}})
    app, _ = app_for([r, fn("after", slow)], [("w", 0, "r", 0), ("r", 0, "after", 0)])
    res = post(app, {"name": "x"})
    assert res.status_code == 201 and res.headers["x-trace"] == "7"
    assert res.json()["body"] == {"name": "x"} and "headers" in res.json()
    assert done == []  # answered while "after" was still running


def test_response_key_all_items_text_and_json():
    app, _ = app_for([respond("r", {"respondWith": "allIncomingItems", "options": {"responseKey": "data.rows"}})], [("w", 0, "r", 0)])
    assert list(post(app).json()) == ["data"] and len(post(app).json()["data"]["rows"]) == 1
    app, _ = app_for([respond("r", {"respondWith": "text", "responseBody": "<b>hi</b>"})], [("w", 0, "r", 0)])
    res = post(app)
    assert res.text == "<b>hi</b>" and res.headers["content-type"].startswith("text/html")
    app, _ = app_for([respond("r", {"respondWith": "json", "responseBody": '{"ok": true}'})], [("w", 0, "r", 0)])
    assert post(app).json() == {"ok": True}


def test_redirect_defaults_to_307_and_binary_is_raw():
    app, _ = app_for([respond("r", {"respondWith": "redirect", "redirectURL": "https://example.test/x"})], [("w", 0, "r", 0)])
    res = post(app)
    assert res.status_code == 307 and res.headers["location"] == "https://example.test/x"

    async def file(ctx, inputs):
        b = {"data": base64.b64encode(b"%PDF-1").decode(), "mimeType": "application/pdf"}
        return [[ctx.new_item({}, inputs[0][0], {"doc": b})]]
    app, _ = app_for([fn("f", file), respond("r", {"respondWith": "binary"})], [("w", 0, "f", 0), ("f", 0, "r", 0)])
    res = post(app)
    assert res.content == b"%PDF-1" and res.headers["content-type"] == "application/pdf" and res.headers["content-length"] == "6"


def test_no_respond_node_reached_gives_empty_response_with_webhook_code():
    async def drop(ctx, inputs):
        return [[]]
    app, _ = app_for([fn("f", drop), respond("r", {})], [("w", 0, "f", 0), ("f", 0, "r", 0)], response_code=202)
    res = post(app)
    assert res.status_code == 202 and res.content == b""


def test_failure_before_respond_is_500_and_second_respond_is_ignored():
    async def boom(ctx, inputs):
        raise JSError("bad")
    app, _ = app_for([fn("f", boom), respond("r", {})], [("w", 0, "f", 0), ("f", 0, "r", 0)])
    res = post(app)
    assert res.status_code == 500 and res.json() == {"message": "Error in workflow"}
    r1, r2 = respond("r1", {"respondWith": "text", "responseBody": "one"}), respond("r2", {"respondWith": "text", "responseBody": "two"})
    app, _ = app_for([r1, r2], [("w", 0, "r1", 0), ("r1", 0, "r2", 0)])
    assert post(app).text == "one"


def test_version_rules_without_a_webhook_and_response_output():
    async def run(r):
        async def t2(ctx, inputs):
            return inputs
        m = NodeSpec("m", "Manual", "n8n-nodes-base.manualTrigger", 1, t2, ["main"], inputs=0)
        ex = Execution(Workflow({"m": m, "r": r}, [("m", 0, "r", 0)]))
        return ex, await ex.run("m", [{"a": 1}])
    ex, res = asyncio.run(run(respond("r", {}, 1.1)))
    assert "No Webhook node found" in str(res.error)
    ex, res = asyncio.run(run(respond("r", {}, 1.0)))
    assert res.error is None and ex.response["body"] == {"a": 1}  # 1.0 does not check
    w = NodeSpec("w", "Webhook", WEBHOOK, 2, trig, ["main"], inputs=0)
    r = respond("r", {"respondWith": "noData"}, 1.3, ("main", "response"))
    ex = Execution(Workflow({"w": w, "r": r}, [("w", 0, "r", 0)]))
    res = asyncio.run(ex.run("w", [{"a": 1}]))
    assert res.error is None
    assert ex.outputs["r"][-1][1][0].json == {"response": {"headers": {}, "statusCode": 200}}
