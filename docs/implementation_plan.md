# Implementation plan

Each phase ends with: tests run, report of what works, remaining limitations, ADR updates, next phase.

| # | Phase | Deliverables | Exit criteria |
|---|---|---|---|
| 1 | Architecture & scaffold | Cargo crate, docs, ADRs, fixtures, CLI stub | fixtures load; CLI `--version`; tests green |
| 2 | Frontend | parser, expr lexer/parser, AST, symbol table, semantic analyzer | all fixtures parse; expression corpus tests |
| 3 | IR | schema, builder, validator, serialization, versioning | fixtures → valid IR; round-trip stable |
| 4 | Analysis & optimization | CFG, data-flow, types, deps, passes, `--no-opt` | pass unit tests; opt on/off equivalent IR semantics |
| 5 | Backend | registry, 14 priority converters, runtime lib, project generator, `compile` CLI | generated projects compile + import |
| 6 | JS translator | JS-subset → Python for Code node | differential tests on corpus |
| 7 | Validation & repair | sandbox, test generation, equivalence, repair loop, secret scan | generated projects pass their tests in sandbox |
| 8 | App | axum + SSE, React UI | upload→progress→download works locally |
| 9 | Packaging | `cargo build --release` → `n8n2py.exe` with embedded UI/runtime | exe compiles fixtures on a clean machine |
| 10 | E2E | real workflows of increasing complexity | report per workflow, gaps fixed or documented |

## Status
- Phase 1 — done (2026-12-14).
- Phase 2 — done (2026-12-14): `src/frontend/` (raw, ast, parser, expr_lexer, expr_parser,
  symbols, semantic, catalog), `n8n2py analyze <wf.json> [--json]`. 20 tests.
  Known limits: regex literals, assignment, `function` and statement blocks inside `{{ }}` are
  treated as Opaque; `$fromAI`/AI sub-connections are parsed but not analysed; the support catalog
  is provisional until converters exist (Phase 5).
- Phase 3 — done (2026-12-14): `src/ir/` (schema, builder, validator, migrations, serialize),
  `n8n2py ir <wf.json> [-o out.json]`. 28 tests total. Known limits: node parameters are carried
  through as typed values but not yet normalised per op/version (converters do that in Phase 5);
  non-`main` (AI) connections are dropped with warning IR103; secret detection is heuristic.
- Quality review before Phase 4 (2026-12-14): fixed exponent numbers (`1e-5`), non-finite
  numbers breaking IR round-trip, comments in expressions, duplicated `$json` path prefixes,
  a stack-overflow crash on deeply nested expressions (now a depth-limit error), missed secrets
  in `{name, value}` header pairs and `Basic`/`Token` auth, validator/builder secret-rule
  mismatch, and wrong Switch output count in expression mode. Regression tests added.
- Phase 4 — done (2026-12-14): `src/analysis/` (cfg, dataflow, types, deps),
  `src/optimize/` (consteval, passes, pass manager), `ir --no-opt/--skip-pass`, analysis
  summary in `analyze`. 46 tests total. Known limits: behaviour preservation of passes is
  argued and unit-tested on IR; executable equivalence (opt on vs off) is tested once code
  generation exists (Phase 7). Static schedule does not model loop-output-first ordering.
- Phase 4 completion (2026-12-14), after a spec audit found gaps: branch/unreachable-path,
  merge and loop analysis; item-processing model with paired-item expression resolution;
  schema propagation with I/O compatibility checks; `redundant_ops` and `prune_dependencies`
  passes; IR 1.2 `requirements`. 52 tests.
- Quality review after Phase 4 (2026-12-14): 13 defects fixed — see
  `docs/reviews/2026-12-14-code-quality.md`. 62 tests.
- Phase 5 — done (2026-12-14): Python backend. `src/backend/` (py syntax tree + printer,
  expression translator, value lowering, converter registry, project generator, embedded
  runtime), `src/validate/` (syntax, lint, imports, generated tests in a scrubbed subprocess with
  a time limit), `src/pipeline.rs` (end-to-end + `migration_report.json`), `n8n2py compile`.
  Python runtime `runtime_py/` (JS semantics, n8n engine, 14 node implementations, webhook
  server, cron scheduler, credential providers). 78 Rust + 22 Python tests; all four supported
  samples compile, pass their generated tests and match n8n behaviour checked by hand.
  Known limits: Code node only `return <expression>;` (statements: Phase 6); no integration
  nodes (Postgres, Slack, ...) yet; HTTP predefined-credential auth, multipart bodies,
  pagination and batching unsupported; Respond-to-Webhook and Wait-for-webhook unsupported;
  generated tests are smoke tests (equivalence: Phase 7); `--zip` moves to Phase 8 (download).
