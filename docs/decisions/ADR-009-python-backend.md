# ADR-009: Python backend and runtime

## Context
The IR must become a maintainable Python project that behaves like n8n. n8n's behaviour lives
in two places: JavaScript expression semantics and the execution engine (item lists, paired
items, v1 depth-first order, retries, error outputs, multi-input waiting).

## Decisions
1. **Thin generated modules over a shared runtime.** Each node becomes
   `workflow/nodes/node_<id>.py` with a readable `PARAMS` table and an `async def run()` that
   calls the node's implementation in `runtime/nodes/`. The graph is a data table
   (`workflow/graph.py`). Rationale: n8n semantics are implemented and tested once; generated
   code stays reviewable; recompiling never needs hand edits.
2. **Expressions compile to Python, not to an interpreter.** Each `{{ }}` becomes a Python
   lambda calling JS-semantics helpers (`J.add`, `O.get`, ...). Optional chaining
   short-circuits the whole chain via walrus temporaries. Anything outside the subset is an
   error at compile time (node `unsupported`, or `partial` with `--allow-stubs`).
3. **Python is emitted from a syntax tree** (`backend/py.rs`), never by gluing strings;
   compound expressions are always parenthesised; docstrings are escaped. Output is
   deterministic (same input → byte-identical files) and formatted with `ruff format` when
   available.
4. **Strict by default.** Unsupported nodes/versions/modes block generation (exit 3) and only
   the report is written; `--allow-stubs` generates `NotImplementedError` stubs and the status
   is `partial`. Compile-time checks reject unsupported constant modes (e.g. Merge join modes).
5. **Only what is needed is generated**: runtime modules, packages in `requirements.txt`,
   credential/secret keys in `.env.example`.
6. **Validation runs generated code only in a child process** with a cleared environment
   (no secrets/PYTHON* inherited), a 300 s limit, and tests that block non-loopback network.
   Missing tools/packages make checks `unverified`, never `passed`. A failure after an HTTP
   node without recorded (pinned) response data is `unverified` — the test cannot know the
   real response shape.
7. **Report statuses**: success (all converted, all checks passed), partial, unverified,
   failed, blocked. Every report lists what was *not* verified (always including equivalence
   with a real n8n run until Phase 7).
8. **Runtime and templates are embedded** in the binary (`include_str!`), so the single exe
   generates complete projects.

## Consequences
Behaviour fixes in the runtime apply to all recompiled projects. Generated projects depend on
their bundled `runtime/` package (copied, not installed). Code-node statements need the JS
translator (Phase 6).
