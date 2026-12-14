"""Engine semantics: execution order, retries, error outputs, disabled nodes, loops."""
import asyncio
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import flow  # noqa: E402


async def passthrough(ctx, inputs):
    return [[ctx.new_item(i.json, i) for i in inputs[0]]]


def spec(id, run=passthrough, outputs=("main",), y=0, **kw):
    return NodeSpec(id, id.upper(), "t", 1, run, list(outputs), position=(0, y), **kw)


def trig():
    return spec("t", inputs=0)


async def nosleep(_):
    return None


def run(wf, items=None):
    return asyncio.run(Execution(wf, sleep=nosleep).run("t", items or [{}]))


def test_v1_runs_branches_depth_first_by_position():
    nodes = {n.id: n for n in [trig(), spec("a", y=0), spec("b", y=100), spec("a2")]}
    wf = Workflow(nodes, [("t", 0, "b", 0), ("t", 0, "a", 0), ("a", 0, "a2", 0)])
    assert run(wf).executed == ["t", "a", "a2", "b"]


def test_legacy_order_is_breadth_first():
    nodes = {n.id: n for n in [trig(), spec("a", y=0), spec("b", y=100), spec("a2")]}
    wf = Workflow(nodes, [("t", 0, "a", 0), ("t", 0, "b", 0), ("a", 0, "a2", 0)], execution_order="legacy")
    assert run(wf).executed == ["t", "a", "b", "a2"]


def test_retry_then_error_output():
    calls = []

    async def flaky(ctx, inputs):
        calls.append(1)
        raise RuntimeError("boom")

    nodes = {n.id: n for n in [trig(), spec("f", flaky, outputs=("main", "error"), on_error="continue_error_output",
                                                retry={"enabled": True, "max_tries": 3, "wait_ms": 10}), spec("e")]}
    r = run(Workflow(nodes, [("t", 0, "f", 0), ("f", 1, "e", 0)]))
    assert len(calls) == 3 and r.error is None
    assert r.items("e") == [{"json": {"error": "boom"}}]


def test_stop_workflow_on_error():
    async def bad(ctx, inputs):
        raise ValueError("x")

    nodes = {n.id: n for n in [trig(), spec("f", bad)]}
    r = run(Workflow(nodes, [("t", 0, "f", 0)]))
    assert r.error is not None and r.error.node == "F"


def test_disabled_node_passes_items_through():
    async def never(ctx, inputs):
        raise AssertionError("must not run")

    nodes = {n.id: n for n in [trig(), spec("d", never, disabled=True), spec("z")]}
    r = run(Workflow(nodes, [("t", 0, "d", 0), ("d", 0, "z", 0)]), [{"a": 1}])
    assert r.items("z") == [{"json": {"a": 1}}]


def test_loop_over_items_batches_then_done():
    async def loop(ctx, inputs):
        return await flow.loop(ctx, inputs, {"batchSize": 2}, 3)

    nodes = {n.id: n for n in [trig(), spec("l", loop, outputs=("done", "loop")), spec("body"), spec("after")]}
    wf = Workflow(nodes, [("t", 0, "l", 0), ("l", 1, "body", 0), ("body", 0, "l", 0), ("l", 0, "after", 0)])
    r = run(wf, [{"n": i} for i in range(5)])
    assert r.error is None
    assert [x["json"]["n"] for x in r.items("after")] == [0, 1, 2, 3, 4]
    assert r.executed.count("body") == 3


def test_paired_item_lineage():
    from runtime.context import NodeRef

    async def check(ctx, inputs):
        out = []
        for i, it in enumerate(inputs[0]):
            ref = NodeRef(ctx.ex, "A", it, i)
            out.append(ctx.new_item({"orig": ref.js_get("item")["json"]["n"]}, it))
        return [out]

    nodes = {n.id: n for n in [trig(), spec("a"), spec("c", check)]}
    r = run(Workflow(nodes, [("t", 0, "a", 0), ("a", 0, "c", 0)]), [{"n": 1}, {"n": 2}])
    assert r.items("c") == [{"json": {"orig": 1}}, {"json": {"orig": 2}}]


# --- filter parameter versions (IF 2.3/2.4, Filter 2.3/2.4, Switch 3.4/3.5) -----------------
from runtime.nodes.conditions import evaluate  # noqa: E402


def test_filter_v3_empty_string_is_null_for_numbers():
    # v1/v2: '' converts to 0, so 0 == '' is true (loose).
    assert evaluate("", 0, "number", "equals", True, False, 2) is True
    # v3+: '' is an empty value, so it is not equal to 0 and `is empty`-style null rules apply.
    assert evaluate("", 0, "number", "equals", True, False, 3) is False
    assert evaluate([], 5, "number", "lt", True, True, 3) is True  # JS: null < 5
    assert evaluate("", None, "number", "notEquals", True, True, 3) is False
    assert evaluate("", 5, "number", "notEquals", True, True, 3) is True
    assert evaluate("", -1, "number", "gt", True, True, 3) is True  # JS: null > -1


def test_null_string_compares_as_empty_string():
    assert evaluate(None, "", "string", "equals", True, True) is True
    assert evaluate(None, "", "string", "contains", True, True) is True
    assert evaluate(None, "x", "string", "notEquals", True, True) is True
    assert evaluate(None, "x", "string", "startsWith", True, True) is False


def test_regex_case_insensitive_v1_to_v3_lowercases_left_only():
    # Pattern is never lowercased; left is lowercased; no `i` flag before v4.
    assert evaluate("ABC", "^abc$", "string", "regex", False, True, 3) is True
    assert evaluate("ABC", "^[A-Z]+$", "string", "regex", False, True, 3) is False


def test_regex_case_insensitive_v4_uses_i_flag():
    assert evaluate("ABC", "^[A-Z]+$", "string", "regex", False, True, 4) is True
    assert evaluate("abc", "^[A-Z]+$", "string", "regex", False, True, 4) is True


def test_loose_boolean_falls_back_to_js_truthiness():
    assert evaluate("hello", None, "boolean", "true", True, False) is True
    assert evaluate("", None, "boolean", "false", True, False) is True


# --- HTTP Request 4.3 / 4.4 ---------------------------------------------------------------
import pytest  # noqa: E402
import httpx  # noqa: E402
from runtime.jsvalues import Unsupported  # noqa: E402
from runtime.nodes.http import _check_redirect, _query_params  # noqa: E402


def test_http_repeated_query_names_by_version():
    pairs = [("a", "1"), ("b", "x"), ("a", "2")]
    assert _query_params(pairs, 4.2, None) == [("a", "2"), ("b", "x")]
    assert _query_params(pairs, 4.3, "brackets") == [("a[]", "1"), ("a[]", "2"), ("b", "x")]
    assert _query_params(pairs, 4.3, "indices") == [("a[0]", "1"), ("a[1]", "2"), ("b", "x")]
    assert _query_params(pairs, 4.3, "repeat") == [("a", "1"), ("a", "2"), ("b", "x")]
    with pytest.raises(Unsupported):
        _query_params(pairs, 4.3, None)


def test_http_cross_origin_redirect_with_credentials():
    def handler(req):
        if req.url.host == "a.test":
            return httpx.Response(302, headers={"location": "https://b.test/x"})
        return httpx.Response(200, json={"auth": req.headers.get("authorization")})
    with httpx.Client(transport=httpx.MockTransport(handler), follow_redirects=True) as c:
        resp = c.get("https://a.test/", headers={"Authorization": "Bearer t"})
    assert resp.json() == {"auth": None}  # httpx drops it, as n8n 4.4+ does by default
    _check_redirect(resp, {"Authorization": "Bearer t"}, None, 4.4, False)
    with pytest.raises(Unsupported):
        _check_redirect(resp, {"Authorization": "Bearer t"}, None, 4.3, False)
    with pytest.raises(Unsupported):
        _check_redirect(resp, {"Authorization": "Bearer t"}, None, 4.5, True)
