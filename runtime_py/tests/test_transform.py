"""Aggregate, Limit, Sort, Remove Duplicates, Summarize: cases n8n's own test workflows do not
cover (those are run by tools/n8n_node_tests.py against an n8n checkout)."""
import asyncio
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime import lodash  # noqa: E402
from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import transform  # noqa: E402


def run(fn, params, items, version=1.0, error=False):
    async def trig(ctx, inputs):
        return inputs

    async def node(ctx, inputs):
        return await fn(ctx, inputs, params, version)
    wf = Workflow({"t": NodeSpec("t", "T", "t", 1, trig, ["main"], inputs=0), "s": NodeSpec("s", "S", "s", version, node, ["main"])},
                  [("t", 0, "s", 0)])
    r = asyncio.run(Execution(wf).run("t", items))
    if error:
        assert r.error is not None
        return str(r.error)
    assert r.error is None, r.error
    return [x["json"] for x in r.items("s")]


def sort_by(field, order="ascending", **opts):
    return {"sortFieldsUi": {"sortField": [{"fieldName": field, "order": order}]}, "options": opts}


def test_sort_is_case_insensitive_and_stable():
    rows = [{"n": "b", "i": 1}, {"n": "A", "i": 2}, {"n": "a", "i": 3}, {"n": "B", "i": 4}]
    assert [r["i"] for r in run(transform.sort, sort_by("n"), rows)] == [2, 3, 1, 4]
    assert [r["i"] for r in run(transform.sort, sort_by("n", "descending"), rows)] == [1, 4, 2, 3]


def test_sort_numbers_nested_and_missing_field():
    rows = [{"a": {"v": 10}}, {"a": {"v": 9}}, {"a": {"v": 100}}]
    assert run(transform.sort, sort_by("a.v"), rows) == [{"a": {"v": 9}}, {"a": {"v": 10}}, {"a": {"v": 100}}]
    assert "Couldn't find the field 'zz'" in run(transform.sort, sort_by("zz"), rows, error=True)


def test_sort_by_code_is_refused():
    assert "Sort with custom code" in run(transform.sort, {"type": "code"}, [{"a": 1}], error=True)


def test_limit_more_than_available():
    assert run(transform.limit, {"maxItems": 5}, [{"a": 1}, {"a": 2}]) == [{"a": 1}, {"a": 2}]
    assert run(transform.limit, {"maxItems": 1, "keep": "lastItems"}, [{"a": 1}, {"a": 2}]) == [{"a": 2}]


def test_aggregate_merge_lists_and_missing():
    p = {"fieldsToAggregate": {"fieldToAggregate": [{"fieldToAggregate": "tags"}]}, "options": {"mergeLists": True}}
    assert run(transform.aggregate, p, [{"tags": ["a", None]}, {"tags": ["b"]}, {}]) == [{"tags": ["a", "b"]}]
    p["options"] = {"keepMissing": True}
    assert run(transform.aggregate, p, [{"tags": "a"}, {}]) == [{"tags": ["a", None]}]


def test_aggregate_duplicate_output_field_is_an_error():
    p = {"fieldsToAggregate": {"fieldToAggregate": [{"fieldToAggregate": "a"}, {"fieldToAggregate": "b", "renameField": True, "outputFieldName": "a"}]}}
    assert "used more than once" in run(transform.aggregate, p, [{"a": 1}], error=True)


def test_remove_duplicates_v2_types_and_previous_executions():
    rows = [{"a": 1}, {"a": True}, {"a": 1}]
    assert "isn't always the same type" in run(transform.remove_duplicates, {}, rows, 2.0, error=True)
    assert run(transform.remove_duplicates, {}, [{"a": 1}, {"a": None}, {"a": 1}], 2.0) == [{"a": 1}, {"a": None}]
    p = {"operation": "removeItemsSeenInPreviousExecutions"}
    assert "deduplication store" in run(transform.remove_duplicates, p, [{"a": 1}], 2.0, error=True)


def test_summarize_js_map_keys_and_object_order():
    # JS Map keys: 1 and "1" and true are different groups; v1.1 keeps the type.
    rows = [{"k": 1, "v": 1}, {"k": "1", "v": 2}, {"k": True, "v": 3}, {"k": 1, "v": 4}]
    p = {"fieldsToSplitBy": "k", "fieldsToSummarize": {"values": [{"aggregation": "sum", "field": "v"}]}}
    assert run(transform.summarize, p, rows, 1.1) == [{"sum_v": 5, "k": 1}, {"sum_v": 2, "k": "1"}, {"sum_v": 3, "k": True}]
    # singleItem output: integer-like keys come first, as in a JS object.
    p["options"] = {"outputFormat": "singleItem"}
    rows = [{"k": "b", "v": 1}, {"k": 2, "v": 1}, {"k": 1, "v": 1}]
    out = run(transform.summarize, p, rows, 1.1)
    assert list(out[0]) == ["1", "2", "b"]


def test_summarize_concatenate_min_max_and_missing_field():
    rows = [{"v": 3}, {"v": "x"}, {"v": None}, {"v": {"a": 1}}]
    p = {"fieldsToSummarize": {"values": [{"aggregation": "concatenate", "field": "v", "separateBy": "other", "customSeparator": "|"},
                                          {"aggregation": "concatenate", "field": "v", "includeEmpty": True},
                                          {"aggregation": "max", "field": "v"}]}}
    out = run(transform.summarize, p, rows, 1.1)[0]
    # Two aggregations with the same output name: the last one wins (Object.fromEntries).
    assert out["concatenated_v"] == '3,x,null,{"a":1}'
    one = {"fieldsToSummarize": {"values": [{"aggregation": "concatenate", "field": "v", "separateBy": "other", "customSeparator": "|"}]}}
    assert run(transform.summarize, one, rows, 1.1)[0]["concatenated_v"] == '3|x|{"a":1}'
    # With "include empty", null is JSON-stringified (typeof null is "object").
    assert run(transform.summarize, {"fieldsToSummarize": {"values": [
        {"aggregation": "concatenate", "field": "v", "includeEmpty": True}]}}, rows, 1.1)[0]["concatenated_v"] == '3,x,null,{"a":1}'
    assert out["max_v"] == 3  # "x" > 3 and {} > 3 are false in JS
    assert run(transform.summarize, {"fieldsToSummarize": {"values": [{"field": "nope"}]}}, rows, 1.1) == [{"count_nope": 0}]
    assert "does not exist in any items" in run(transform.summarize, {"fieldsToSummarize": {"values": [{"field": "nope"}]}}, rows, 1.0, error=True)


@pytest.mark.parametrize("path,expected", [("a[0].b", ["a", "0", "b"]), ('a["x.y"]', ["a", "x.y"]), ("a.b.c", ["a", "b", "c"])])
def test_lodash_paths(path, expected):
    assert lodash.to_path(path) == expected


def test_lodash_equality_and_lt():
    assert not lodash.is_equal(1, True) and lodash.is_equal({"a": [1]}, {"a": [1.0]})
    assert lodash.lt("B", "a") and lodash.lt(None, 1) and not lodash.lt("a", 1)
