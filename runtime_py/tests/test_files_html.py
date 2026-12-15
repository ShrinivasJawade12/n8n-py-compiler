"""Extract from File, Convert to File, HTML: cases n8n's own test workflows do not cover (those
are compared with n8n's pinned output by compiling n8n's test workflows; see ADR-018)."""
import asyncio
import base64
import io
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from runtime.binary import node_base64, prepare, pretty_bytes  # noqa: E402
from runtime.engine import Execution, NodeSpec, Workflow  # noqa: E402
from runtime.nodes import files, html  # noqa: E402


def run(stages, items, error=False):
    """stages: [(fn, params, version)]; returns the last node's items (json and binary)."""
    async def trig(ctx, inputs):
        return inputs

    nodes = {"t": NodeSpec("t", "T", "t", 1, trig, ["main"], inputs=0)}
    edges, prev = [], "t"
    for k, (fn, params, version) in enumerate(stages):
        async def node(ctx, inputs, fn=fn, params=params, version=version):
            return await fn(ctx, inputs, params, version)
        nodes[f"n{k}"] = NodeSpec(f"n{k}", f"N{k}", "x", version, node, ["main"])
        edges.append((prev, 0, f"n{k}", 0))
        prev = f"n{k}"
    r = asyncio.run(Execution(Workflow(nodes, edges)).run("t", items))
    if error:
        assert r.error is not None
        return str(r.error)
    assert r.error is None, r.error
    return r.items(prev)


def file_item(data: bytes, name="f.txt", mime=None):
    return {"json": {}, "binary": {"data": prepare(data, name, mime)}}


def test_pretty_bytes_and_node_base64():
    assert [pretty_bytes(n) for n in (0, 999, 1000, 1536, 1_000_000)] == ["0 B", "999 B", "1 kB", "1.54 kB", "1 MB"]
    assert node_base64("aGVs bG8") == b"hello"          # Node ignores characters outside the alphabet
    assert node_base64("aGVsbG8-_w==") == b"hello>\xff"  # and accepts URL-safe characters


def test_to_binary_strict_base64_from_version_1_2():
    rows = [{"b": "not base64!!x"}]
    params = {"operation": "toBinary", "sourceProperty": "b", "options": {}}
    assert "is not valid Base64 data" in run([(files.convert_to_file, params, 1.2)], rows, error=True)
    out = run([(files.convert_to_file, params, 1.1)], rows)  # lenient before 1.2
    # No MIME type is known when the extension is looked up, so n8n names the file just "file".
    assert out[0]["json"] == {} and out[0]["binary"]["data"]["fileName"] == "file"


def test_to_binary_data_uri_sets_mime_type():
    png = base64.b64encode(b"\x89PNG\r\n\x1a\nxxxx").decode()
    out = run([(files.convert_to_file, {"operation": "toBinary", "sourceProperty": "u", "options": {}}, 1.2)],
              [{"u": f"data:image/png;base64,{png}"}])
    b = out[0]["binary"]["data"]
    assert (b["mimeType"], b["fileType"], b["fileExtension"], b["fileName"]) == ("image/png", "image", "png", "file.png")


def test_to_text_then_extract_text_round_trip_with_bom():
    out = run([(files.convert_to_file, {"operation": "toText", "sourceProperty": "t", "options": {"addBOM": True}}, 1.1),
               (files.extract_from_file, {"operation": "text", "options": {}}, 1.0)], [{"t": "héllo"}])
    assert out[0]["json"] == {"data": "héllo"}  # iconv-lite strips the BOM by default


def test_to_json_once_and_each():
    rows = [{"a": 1}, {"a": 2}]
    once = run([(files.convert_to_file, {"operation": "toJson", "options": {"format": True}}, 1.1)], rows)
    assert len(once) == 1 and base64.b64decode(once[0]["binary"]["data"]["data"]) == b'[\n  {\n    "a": 1\n  },\n  {\n    "a": 2\n  }\n]'
    each = run([(files.convert_to_file, {"operation": "toJson", "mode": "each", "options": {}}, 1.1)], rows)
    assert [base64.b64decode(x["binary"]["data"]["data"]) for x in each] == [b'{"a":1}', b'{"a":2}']


def test_csv_round_trip_flattens_and_quotes():
    rows = [{"name": 'say "hi", ok', "nested": {"x": 1}, "flag": True}, {"name": "b", "extra": ""}]
    out = run([(files.convert_to_file, {"options": {}}, 1.1),
               (files.extract_from_file, {"options": {"enableBOM": True}}, 1.1)], rows)
    assert [o["json"] for o in out] == [{"name": 'say "hi", ok', "nested.x": "1", "flag": "TRUE"}, {"name": "b"}]


def test_csv_without_header_row_keeps_column_indexes():
    out = run([(files.extract_from_file, {"options": {"headerRow": False}}, 1.1)], [file_item(b"a,,c\n\nd,e,f\n", "x.csv")])
    assert [o["json"] for o in out] == [{"row": {"0": "a", "2": "c"}}, {"row": {"0": "d", "1": "e", "2": "f"}}]


def test_csv_bad_record_fails_from_1_1_but_version_1_keeps_earlier_rows():
    item = file_item(b"a,b\n1,2\n3\n4,5\n", "x.csv")
    assert "Invalid Record Length" in run([(files.extract_from_file, {"options": {}}, 1.1)], [item], error=True)
    assert [o["json"] for o in run([(files.extract_from_file, {"options": {}}, 1.0)], [item])] == [{"a": "1", "b": "2"}]


def test_xlsx_dates_depend_on_version():
    import datetime as dt

    from openpyxl import Workbook

    wb = Workbook()
    wb.active.append(["when", "n"])
    wb.active.append([dt.datetime(2024, 1, 2, 12, 0), 2.0])
    bio = io.BytesIO()
    wb.save(bio)
    item = file_item(bio.getvalue(), "x.xlsx")
    new = run([(files.extract_from_file, {"operation": "xlsx", "options": {}}, 1.2)], [item])
    old = run([(files.extract_from_file, {"operation": "xlsx", "options": {}}, 1.1)], [item])
    assert new[0]["json"] == {"when": "2024-01-02T12:00:00.000Z", "n": 2}
    assert old[0]["json"] == {"when": 45293.5, "n": 2}  # spreadsheet serial number before 1.2


def test_pdf_page_count_and_keep_source():
    from pypdf import PdfWriter

    w = PdfWriter()
    w.add_blank_page(100, 100)
    w.add_blank_page(100, 100)
    bio = io.BytesIO()
    w.write(bio)
    item = {"json": {"id": 7}, "binary": {"data": prepare(bio.getvalue(), "a.pdf")}}
    out = run([(files.extract_from_file, {"operation": "pdf", "options": {"keepSource": "both", "joinPages": False}}, 1.0)], [item])
    j = out[0]["json"]
    assert (j["id"], j["numpages"], j["text"]) == (7, 2, ["", ""]) and "data" in out[0]["binary"]


def test_not_utf8_without_encoding_is_refused_not_guessed():
    msg = run([(files.extract_from_file, {"operation": "text", "options": {}}, 1.0)], [file_item("café".encode("latin-1"))], error=True)
    assert "Encoding" in msg
    ok = run([(files.extract_from_file, {"operation": "text", "options": {"encoding": "latin1"}}, 1.0)],
             [file_item("café".encode("latin-1"))])
    assert ok[0]["json"] == {"data": "café"}


def template(version):
    params = {"operation": "generateHtmlTemplate", "html": "<div>{{ $json.v }}</div>",
              "__resolvables": ["<p>1$&2 1$$2 '^[0-9]+$'</p>"], "__resolvable_texts": ["{{ $json.v }}"]}
    return run([(html.html, params, version)], [{}])[0]["json"]["html"]


def test_template_resolution_matches_n8n_unit_test_for_both_versions():
    # n8n's Html.node.test.ts: 1.3 inserts values literally, 1.2 applies JavaScript `$` patterns.
    assert template(1.3) == "<div><p>1$&2 1$$2 '^[0-9]+$'</p></div>"
    assert template(1.2) == "<div><p>1{{ $json.v }}2 1$2 '^[0-9]+</div></p></div>"


def test_extract_attribute_value_and_text_options():
    doc = '<div id="a" class="c"><select><option value="1">one</option><option value="2" selected>two</option></select>' \
          '<p>  x\n  y </p><p>z</p></div>'
    params = {"operation": "extractHtmlContent", "options": {"cleanUpText": True}, "extractionValues": {"values": [
        {"key": "attrs", "cssSelector": "div", "returnValue": "attribute"},
        {"key": "id", "cssSelector": "div", "returnValue": "attribute", "attribute": "id"},
        {"key": "sel", "cssSelector": "select", "returnValue": "value"},
        {"key": "ps", "cssSelector": "p", "returnArray": True},
        {"key": "none", "cssSelector": "table"}]}}
    out = run([(html.html, params, 1.1)], [{"data": doc}])[0]["json"]
    assert out == {"attrs": {"id": "a", "class": "c"}, "id": "a", "sel": "2", "ps": ["x y", "z"]}


def test_html_to_text_lists_and_wrapping():
    long = " ".join(["word"] * 30)
    params = {"operation": "extractHtmlContent", "options": {},
              "extractionValues": {"values": [{"key": "t", "cssSelector": "body"}]}}
    out = run([(html.html, params, 1.2)], [{"data": f"<ul><li>a</li><li>b</li></ul><ol><li>c</li></ol><p>{long}</p>"}])
    text = out[0]["json"]["t"]
    assert text.startswith(" * a\n * b\n\n1. c\n\n")
    assert all(len(line) <= 80 for line in text.splitlines())


def test_convert_to_html_table():
    params = {"operation": "convertToHtmlTable", "options": {"customStyling": True, "capitalize": True}}
    out = run([(html.html, params, 1.2)], [{"first_name": "a", "ok": True}, {"first_name": "b", "n": None}])
    assert out[0]["json"]["table"] == (
        "<table  ><thead  ><tr><th>First Name</th><th>Ok</th><th>N</th></tr></thead><tbody>"
        '<tr  ><td  >a</td><td  ><input type="checkbox" checked="checked"/></td><td  >undefined</td></tr>'
        "<tr  ><td  >b</td><td  >undefined</td><td  >null</td></tr></tbody></table>")
