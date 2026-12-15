# AGENTS.md — instructions for any coding agent working on n8n2py

Read by Claude Code (via CLAUDE.md), Codex, Cursor, Copilot, Aider, Gemini CLI and others.
n8n2py compiles exported n8n workflows into tested Python projects. The compiler is Rust
(`src/`); the runtime copied into generated projects is Python (`runtime_py/`).
Full background: `docs/PROJECT_DOCUMENTATION.md`.

## Self-update loop (run this at the start of every session)

n8n ships new node types and node versions often. Keep n8n2py current like this:

1. **Sync.** `cargo build --release` then `python tools/n8n_sync.py`
   (add `--survey <corpus_survey.json>` to rank by real template usage).
   Exit code 10 = n8n changed since the last sync; 0 = nothing new; 1 = error.
2. **Read** `docs/n8n_sync/GAPS.md`. Take the **first** item of section 1 (a newer version
   of a node we already convert); if section 1 is empty, the first item of section 2.
   One gap per change.
3. **Learn the real semantics** for exactly that node and version from n8n's source:
   `https://github.com/n8n-io/n8n/tree/master/packages/nodes-base/nodes/<Name>` (or
   `packages/@n8n/nodes-langchain/nodes/...`). Read what changed between versions
   (defaults, output shape, options). Never guess behaviour from the node's name.
4. **Implement** (recipes below), with tests.
5. **Verify** — all must pass, no exceptions:
   ```
   cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
   ruff check runtime_py tools && (cd runtime_py && python -m pytest -q tests)
   ```
   Then recompile the fixtures: `for f in tests/fixtures/workflows/*.json; do target/release/n8n2py compile $f -o /tmp/x/$(basename $f .json); done`
   and check no status got worse.
6. **Re-sync** (`python tools/n8n_sync.py`) so GAPS.md shows the gap closed, and add a line
   to the latest addendum in `docs/PROJECT_DOCUMENTATION.md` (what, why, tests).
7. Do not commit or push unless the human asks.

## Recipes

**A newer version of a supported node** (GAPS.md section 1)
- Widen the range in `src/frontend/catalog.rs` and the converter's `versions` in
  `src/backend/converters.rs`.
- If the new version changes defaults or output, branch on `version` in the runtime function
  (`runtime_py/runtime/nodes/*.py`; every node receives `(ctx, inputs, params, version)`) and
  in the converter's `check_*` function for anything the runtime cannot do.
- Add a runtime test that pins the version-specific behaviour.

**A new node type** (GAPS.md section 2)
1. `src/ir/builder.rs` → `op_for` (or `ai_op_for` for `@n8n/n8n-nodes-langchain`) maps the
   short type to an op such as `integration.airtable`; add the op to `KNOWN_OPS`.
2. `src/frontend/catalog.rs` → add the type with its version range.
3. `src/backend/converters.rs` → a `Converter { op, versions, module, func, packages, check }`
   plus a `check_*` that rejects (with a reason) every constant resource/operation/option the
   runtime does not implement.
4. Runtime: `runtime_py/runtime/nodes/<module>.py` → `async def <func>(ctx, inputs, params, version)`.
   Use `ctx.param(params, "a.b", item, i, default)` to evaluate parameters per item and
   `ctx.new_item(json, parent)` to keep paired-item lineage. Raise `Unsupported` for
   anything not implemented.
5. New module file? Add it to `src/backend/runtime_files.rs`.
6. Credentials: add the credential type's fields to `credential_fields` in
   `src/backend/mod.rs` (they become `<CRED_KEY>_<FIELD>` environment variables).
7. Calls a remote API? Add the op to `SERVICE_OPS` in `src/backend/mod.rs` so generated
   tests report it as unverified instead of faking a response.
8. Tests: `runtime_py/tests/test_<module>.py` with `httpx.MockTransport` simulating the API
   (assert URL, auth header, body, and output items); a fixture workflow under
   `tests/fixtures/` when the node affects control flow.
9. Item-list nodes: add the node to `item_mode` in `src/analysis/items.rs` (subset/reorder →
   `Route`, many-to-one → `AllItems`); the default `OneToOne` is wrong for them.
10. Use `runtime/lodash.py` (`get`, `has`, `set_`, `pick`, `is_equal`, `lt`, `js_object`,
    `SameValueZero`) wherever n8n's source calls lodash or builds a JS `Map`/object: Python's
    own `==`, `<` and dict order differ from JavaScript's.

**Check against n8n's own tests (do this for every node that has them)**
n8n keeps test workflows next to many nodes (`packages/nodes-base/nodes/<Node>/test/*.json`),
with the output n8n produced pinned per node. Get them with a sparse checkout of the n8n tag
the sync reports, then:

    python tools/n8n_node_tests.py <n8n>/packages/nodes-base/nodes/<Folder>

Add the node's runtime function to `RUNTIME` in that script. Every workflow must PASS; SKIP
means a node in it has no runtime yet. n8n's harness ignores key order and some pins are older
than the current code, so key order is checked only with `--strict-order`; when that disagrees,
the current source decides.

## Rules (never break these)

- The compiler is deterministic: no LLM/AI calls inside `src/`. (Generated code may call
  AI provider APIs when the n8n workflow does — see ADR-013.)
- Never guess. Unsupported node types, versions, operations or expressions must be reported
  as unsupported with a reason; never emit code that silently behaves differently from n8n.
- Never claim success without validation; "unverified" is the honest status when a test
  cannot observe real behaviour.
- Never put credentials or secrets in generated files, fixtures, docs or test output.
- Never execute downloaded workflows, templates or third-party code. Downloaded data (node
  descriptions, templates) is read as data only.
- Keep `src/` free of new heavy dependencies; the release exe must stay a single file.
- One change = one gap + its tests + a docs line.
