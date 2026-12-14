"""Generated smoke tests: each trigger runs the whole workflow with mocked HTTP, instant waits
and fake credentials, and must finish without errors. Stubbed (unmigrated) nodes are expected
to fail and are reported as xfail, never as passed."""
from __future__ import annotations

import asyncio
import datetime as _dt
import json
from pathlib import Path

import pytest

from runtime.engine import Execution
from workflow.graph import EDGES, NODES, STUBS, TRIGGERS, WORKFLOW

FIXTURES = json.loads((Path(__file__).parent / "fixtures.json").read_text(encoding="utf-8"))
FIXED_NOW = _dt.datetime(2024, 1, 15, 12, 0, 0, tzinfo=_dt.timezone.utc)


def _http():
    if not FIXTURES["http"]:
        return None
    import httpx

    def responder(body):
        return httpx.MockTransport(lambda request: httpx.Response(200, json=body))

    mocks = {node: responder(body) for node, body in FIXTURES["http"].items()}
    mocks["*"] = responder({})
    return mocks


async def _no_sleep(_seconds):
    return None


def run_trigger(trigger: str):
    ex = Execution(WORKFLOW, now=lambda: FIXED_NOW, sleep=_no_sleep, http=_http())
    return asyncio.run(ex.run(trigger, FIXTURES["triggers"][trigger]))


def test_graph_is_consistent():
    for src, out, dst, inp in EDGES:
        assert src in NODES and dst in NODES
        assert 0 <= out < len(NODES[src].outputs), (src, out)
        assert inp >= 0
    assert TRIGGERS, "workflow has no trigger"


@pytest.mark.parametrize("trigger", sorted(TRIGGERS))
def test_trigger_runs_end_to_end(trigger, monkeypatch):
    for key, value in FIXTURES["env"].items():
        monkeypatch.setenv(key, value)
    result = run_trigger(trigger)
    if result.error is not None and isinstance(result.error.error, NotImplementedError):
        failed = WORKFLOW.by_name[result.error.node].id
        assert failed in STUBS, result.error
        pytest.xfail(f"node '{result.error.node}' was not migrated (stub)")
    unpinned = [n for n in FIXTURES["http_unpinned"] if n in result.executed]
    if result.error is not None and unpinned:
        pytest.skip(f"cannot verify past HTTP node(s) {unpinned} without a recorded response "
                    f"(pin their output data in n8n and recompile): {result.error}")
    assert result.error is None, result.error
    assert result.executed[0] == trigger
