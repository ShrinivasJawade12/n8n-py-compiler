# ADR-018: Extract from File, Convert to File, HTML

Date: 2026-12-15 · Status: accepted

## Context
Extract from File (50 templates), HTML (26) and Convert to File were among the largest blockers.
Sources read: n8n@2.50.11 `nodes-base/nodes/Files`, `SpreadsheetFile/v2`, `Html`,
`utils/binary.ts`, `utils/utilities.ts`, core `prepareBinaryData`.

## What is supported
- **Extract from File** 1–1.2: CSV, xlsx, PDF, text, XML, JSON, "move file to base64 string";
  keep-source options; CSV header/no-header, delimiter, from-line, max rows, empty cells;
  version 1 keeps rows read before a CSV error, later versions fail (as n8n).
- **Convert to File** 1–1.2: CSV, xlsx, JSON (once / each, format), text, base64 → file with
  the 1.2 strict base64 check and data-URI handling. Binary metadata (mimeType, fileType,
  fileExtension, fileName, fileSize as pretty-bytes) is built like core `prepareBinaryData`.
- **HTML** 1–1.3: generate template, extract content (CSS selectors; text / html / attribute /
  value; arrays; trim and clean-up), convert to HTML table. Parsing uses html5lib (the HTML5
  spec algorithm, as parse5 behind cheerio) and serializes like parse5 (attribute order kept,
  `&quot;`, no `/>`).
- Template placeholders: n8n stores the template as plain text and resolves each `{{ … }}`
  itself as `String(value)`. The frontend turns each placeholder into an expression
  (`__resolvables`); the runtime puts the values back, with the 1.2 `String.replace` quirks
  (`$&`, `$$`, `` $` ``, `$'`) reproduced.

## Checked against n8n
n8n's own test workflows (`Files/test/convert_extract.workflow.json`, `Html/test/
extractHtmlContent.workflow.json`) were compiled with n8n2py and every node's output compared
with n8n's pinned output: 5 of 5 and 7 of 7 identical (branches for refused formats removed).
n8n's HTML template unit test (both versions) is reproduced in `test_files_html.py`.

## Known differences (reported, never SUCCESS)
A new per-node `differences` list in the report; any entry keeps the status at UNVERIFIED:
PDF text (pypdf, not pdf.js), xlsx read with openpyxl, CSV/xlsx written by the runtime (not
SheetJS), HTML "text" from version 1.2 (port of html-to-text; tables may differ).

## Refused
xls, ods, RTF, HTML-file and iCal formats; spreadsheet "Range". Non-UTF-8 files without an
Encoding option stop with a clear message: n8n guesses with chardet and the guess is not
reproduced.
