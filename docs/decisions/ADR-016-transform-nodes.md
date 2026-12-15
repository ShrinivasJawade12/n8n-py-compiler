# ADR-016: Transform nodes, lodash semantics, and n8n's own tests as the reference

Date: 2026-12-15 · Status: accepted

## Context
After AI and service nodes, the most common data-node blockers in the 600 templates were
Aggregate (65 templates), Limit, Sort, Remove Duplicates and Summarize. Their n8n code
(`packages/nodes-base/nodes/Transform`, n8n@2.50.11) relies heavily on lodash and on
JavaScript `Map`/object behaviour.

## Decision
1. **Five nodes added**, following n8n's source line by line:
   Aggregate 1, Limit 1, Sort 1, Remove Duplicates 1–2, Summarize 1–1.1.
2. **Refused, with a reason:** Sort by custom code (it runs user JavaScript in n8n's sandbox) and
   Remove Duplicates "remove items processed in previous executions" (it needs n8n's persistent
   deduplication store).
3. **`runtime/lodash.py`** reproduces what these nodes depend on: lodash path syntax
   (`a[0].b`, literal `"a.b"` keys), `get`/`has`/`set`/`pick`, `isEqual` (no `1 == true`),
   `lt` (string comparison only when both are strings), `flattenKeys`, JS `Map`/`Set` key
   equality (`SameValueZero`), and JS object key order (integer-like keys first).
4. **n8n's own test workflows are the reference.** `tools/n8n_node_tests.py` runs the test
   workflows n8n ships next to each node through our runtime and compares with n8n's pinned
   outputs. It reads them as data from a local n8n checkout and never runs n8n code; nothing
   from them is copied into this repository.

## Result
- n8n's own tests: **8 of 8** applicable workflows pass (Aggregate, Limit, Remove Duplicates,
  Split Out ×2, Summarize ×3); 1 skipped because it uses n8n's Debug Helper node.
- Finding: some pinned outputs list keys in an older order than n8n 2.50.11's code produces
  (Split Out "selected other fields", Summarize split keys). n8n's harness ignores key order,
  so the current source decides; `--strict-order` shows these differences.
- 600 templates: fully convertible 30 → 32; Aggregate no longer among the blockers.
- 13 new runtime tests (92 Python tests in all); 111 Rust tests; a new sample workflow
  `tests/fixtures/workflows/07_transform_nodes.json` compiles to SUCCESS.

## Known gaps
- An Aggregate or Summarize output item pairs with all its source items. Our runtime keeps one
  parent per item, so `$('Node').item` through these nodes resolves only when there was a
  single source item (n8n reports ambiguity in some of the other cases).
- JS object key order (integer-like keys first) is applied in Summarize; the rest of the
  runtime still keeps insertion order, which differs from n8n only for integer-like keys.
