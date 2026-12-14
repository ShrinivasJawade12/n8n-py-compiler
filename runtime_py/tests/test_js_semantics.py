"""Runtime JavaScript-semantics tests (values checked against Node.js behaviour)."""
import math
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime import jsobjects as O  # noqa: E402
from runtime import jsvalues as J  # noqa: E402

U = J.U


@pytest.mark.parametrize(
    "a,b,want",
    [(1, "2", "12"), ("a", None, "anull"), (1, True, 2), ([1, 2], 3, "1,23"), (0.1, 0.2, 0.30000000000000004), ({}, "", "[object Object]")],
)
def test_add(a, b, want):
    assert J.add(a, b) == want


def test_number_to_string():
    assert [J.to_str(x) for x in (1.0, 1e21, 1e-7, 123.456, -0.0, math.inf)] == ["1", "1e+21", "1e-7", "123.456", "0", "Infinity"]


def test_comparisons_and_equality():
    assert J.loose_eq(None, U) and not J.strict_eq(None, U)
    assert J.loose_eq("1", 1) and not J.strict_eq("1", 1)
    assert J.lt("10", 9) is False and J.lt("10", "9") is True
    assert J.gt(U, 0) is False


def test_truthiness_and_logic():
    assert [J.truthy(x) for x in ("", "0", 0, [], {}, math.nan, U, None)] == [False, True, False, True, True, False, False, False]
    assert J.or_(0, lambda: "x") == "x" and J.nullish(0, lambda: "x") == 0


def test_arith():
    assert J.div(1, 0) == math.inf and math.isnan(J.div(0, 0)) and J.mod(-7, 3) == -1 and J.pow_(2, 10) == 1024


def test_strings_and_arrays():
    assert O.call("a,b,,c", "split", [","]) == ["a", "b", "", "c"]
    assert O.call([3, 20, 100], "sort", []) == [100, 20, 3]
    assert O.call([1, 2, 3], "reduce", [lambda a, b, *_: J.add(a, b)]) == 6
    assert O.call(" x ", "trim", []) == "x"
    assert O.get("héllo", "length") == 5 and O.get([1], 5) is U
    assert O.call(1.005, "toFixed", [2]) == "1.00" and O.call(2.345, "toFixed", [1]) == "2.3"


def test_member_access_errors_like_js():
    with pytest.raises(J.JSError, match="Cannot read properties of undefined"):
        O.get(U, "x")
    assert O.get(U, "x", optional=True) is U


def test_globals():
    g = O.GLOBALS
    assert g["Math"].js_call("round", [2.5]) == 3 and g["Math"].js_call("round", [-2.5]) == -2
    assert g["parseInt"]("42px") == 42 and math.isnan(g["parseInt"]("px"))
    assert g["JSON"].js_call("stringify", [{"a": [1, U, None]}]) == '{"a":[1,null,null]}'
    assert g["Object"].js_call("keys", [{"a": 1, "b": 2}]) == ["a", "b"]


def test_template_rendering():
    assert J.n8n_template(["x=", {"a": 1}, " y=", None, U]) == 'x={"a":1} y='
    assert J.tpl(["a", None, U]) == "anullundefined"


def test_unsupported_is_loud():
    with pytest.raises(J.Unsupported):
        O.call([1], "copyWithin", [])
