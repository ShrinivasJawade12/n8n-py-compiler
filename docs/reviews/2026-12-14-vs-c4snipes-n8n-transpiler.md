# Comparison with c4snipes/n8n-transpiler (2026-12-14)

- **Source:** https://github.com/c4snipes/n8n-transpiler, commit `b996ed5` (5 commits, Python, about 11k lines).
- **How it was checked:** I cloned it read-only and did not execute any of its code. I read its README,
  `docs/` and key emitters. Then I ran **our** compiler on all 24 of its workflows
  (10 `examples/` + 14 `tests/fixtures/`).

## 1. Result of running our compiler on their 24 workflows

| Outcome | Count | Workflows |
|---|---|---|
| success | 9 | health_monitor, retry_with_backoff, saas_poll_sync, stock_reorder, code_node, manual_only, manual_set_http, schedule_basic, webhook_basic |
| unverified | 1 | expressions_demo: no input data, so the HTTP URL becomes `/users` (n8n fails too); after the fix below it is reported as unverified, not failed |
| blocked | 14 | Caused by four gaps, listed below |

The gaps that blocked 14 workflows:

| Gap in our compiler | Workflows blocked |
|---|---|
| HTTP Request `authentication: predefinedCredentialType` (n8n's built-in credential types) | 6 (crm_db_sync, order_processing, http_api_key_query, http_basic_auth, http_bearer, http_header_auth) |
| Switch **v1** | 3 (incident_routing, lead_enrichment, switch_routing) |
| Merge **v1** | 2 (content_aggregation, if_branching) |
| **Stop and Error** node (no converter) | 3 (form_validation, order_processing, all_simple_nodes) |
| Slack (integration) | 1 (with_unsupported, which is meant to be unsupported) |

Every blocked case was reported with node name, type and reason. None was silently
"converted".

**Bug found and fixed by this check:** a failure *at* an HTTP node with no recorded
response was classified as `failed`. Only failures *after* such a node were classed as
`unverified`. Now both are `unverified`. The template was updated, and the 9 end-to-end tests pass.

### Update after closing the gaps (same day)

Stop and Error, HTTP `predefinedCredentialType` auth (httpHeaderAuth, httpBasicAuth, httpQueryAuth,
httpBearerAuth), Switch v1 and Merge v1/v2 were added. Generated tests now treat a Stop and Error
firing as the workflow's own designed outcome. Re-run on the same 24 workflows:

| Outcome | Before | After |
|---|---|---|
| success | 9 | **21** |
| unverified | 1 | 1 (expressions_demo: empty input → empty URL; n8n fails the same way) |
| blocked | 14 | 2 |

The two still blocked are `http_bearer` and `with_unsupported`:
- `http_bearer` uses a credential type named `bearerAuth`. That isn't one of n8n's generic HTTP types
  (n8n's is `httpBearerAuth`), so it is reported rather than guessed.
- `with_unsupported` uses Slack, and is meant to be unsupported.

## 2. Design comparison

| Aspect | c4snipes/n8n-transpiler | n8n2py (ours) |
|---|---|---|
| Language / delivery | Python package (uv) | Rust, single 2.5 MB exe with embedded runtime |
| Direction | **Both**: n8n → Python and Python → n8n (`py2n8n`) | n8n → Python only |
| Pipeline | parse → IR (pydantic) → codegen (Python `ast`) | frontend → IR (versioned, validated) → analysis → optimization → codegen (syntax tree) → validation → report |
| Data model | Each node works on **one dict** ("SINGLE"), or a list after joins | n8n's **item lists** per input/output, with paired-item lineage |
| IF / Switch | A branch flag plus `if` guards around the downstream code | Items routed per output, item by item, as n8n does |
| Merge | `[v for v in (a, b) if v is not None]` (append only) | append, combine by position/fields/all, choose branch |
| Expressions | Translated to **native Python operators** (`a + b`, `==`, `and/or`) | Translated to **JavaScript-semantics helpers** (`J.add`, `J.loose_eq`, …) |
| Method calls (`.toLowerCase()`, `.filter(x => …)`, `$now.minus(...)`) | Not supported → TODO string | Supported (String/Array/Number methods, arrow functions, Luxon subset) |
| Unsupported expression | Becomes the string `"TODO: translate expression: …"` plus a warning; the compile still succeeds | Node `unsupported` (blocked) or `partial` with `--allow-stubs`; raises at runtime |
| Unsupported node | Hard-fail; `--allow-stubs` gives `NotImplementedError` | Same (we adopted this idea from them earlier) |
| Retries / `onError` / `continueOnFail` | "Recorded but ignored in v1 (always fail-fast)" | Implemented (retry caps, error output, continue regular output) |
| v1 vs legacy execution order | Topological sort | Implemented both |
| Loop Over Items, Filter, Split Out | Not supported | Supported |
| Stop and Error | Supported | **Missing** |
| HTTP credentials | 5 types incl. n8n's predefined types (`httpBasicAuth`, `apiKeyAuth`, …) | Generic types only: **predefined missing** |
| Old node versions (Switch v1, Merge v1) | Supported | **Missing** |
| Secrets in parameters | Credentials only | Credentials, plus literal secrets lifted to env vars and redaction of notes and pinned data |
| Optimization | None | 9 passes with `--no-opt` |
| Static analysis | Mode inference | CFG, branches, loops, data flow, types, dependencies, ~45 diagnostic codes |
| Validation of output | Tests in their repo | Every compile parses, lints, imports and runs generated tests; honest statuses |
| Expression equivalence testing | **JS oracle** (`py-mini-racer` runs the original JS and compares) | Hand-checked expectations; no JS oracle yet |
| Pull workflow from a live n8n | **Yes** (`pull`, REST API) | No |
| Cron output | `crontab.example` plus runner | Built-in scheduler (`main.py serve`) |
| Generated code shape | One readable `workflow.py` function (very readable) | Per-node modules plus a runtime package (more files; behaviour lives in the runtime) |
| Tests | 288 test functions | 78 Rust + 22 Python |

## 3. Assessment

**Where theirs is stronger:**
1. **Readability of the output.** Their `workflow.py` reads like hand-written Python.
2. **Reverse direction** (workflows-as-code round trip).
3. **JS oracle** for testing expressions against real JavaScript.
4. **Breadth on common real-world shapes:** predefined credentials, Stop and Error, old Switch/Merge versions.
5. **Larger test suite**, and `pull` from a running n8n.

**Where ours is stronger (behaviour fidelity, the brief's main requirement):**
1. **Items, not one dict.** n8n runs every node on lists of items. Their single-dict model
   changes results whenever a node outputs more than one item (e.g. an HTTP call returning
   an array, or Split Out).
2. **JavaScript semantics.** For example, `"1" + 2` is `"12"` in n8n but a Python `TypeError` in
   their output; `"10" < "9"` and `null == undefined` also differ. Ours reproduces JS.
3. **Error handling and retries** run as configured; theirs ignores them.
4. **Unsupported expressions** never compile to placeholder strings that look like data.
5. Loops, Filter, Split Out, Merge modes, v1 ordering, secret lifting, optimization,
   analysis, and self-validation with a report that lists what was not verified.

## 4. What to take from this (recommended)

| Action | Phase | Why |
|---|---|---|
| Add **Stop and Error** converter | now (small) | Common node; blocks 3 of their 10 examples |
| Add **HTTP predefined credential types** (httpBasicAuth, httpHeaderAuth, httpQueryAuth, httpBearerAuth, apiKeyAuth, httpCustomAuth) | now (small) | Blocks 6 of their 24 workflows |
| Add **Switch v1/v2** and **Merge v1** converters | now (medium) | Older exports are common |
| Use their 24 workflows as an extra regression corpus (data only, licence permitting) | Phase 10 | Real-world shapes |
| **JS oracle**: differential-test our expression translator against Node.js (when Node is installed) | Phase 7 | Deterministic proof of JS equivalence; no AI involved |
| `pull` from n8n API (read-only) | Phase 8 | Convenience |
| Optional single-file "readable" output layout | later | Readability for simple workflows |

Not adopted: translating expressions to native Python operators (it loses n8n semantics), and
TODO-string placeholders (they produce wrong data silently).
