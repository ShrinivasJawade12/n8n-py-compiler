# Architecture

## Goals
- Input: exported n8n workflow JSON. Output: modular Python project + `migration_report.json`.
- **Fully deterministic. No AI/LLM anywhere.** Anything not provably convertible is reported as
  unsupported (stub raises `NotImplementedError`); never guessed, never silently dropped.
- Compiler written in **Rust**; delivered as a single native `n8n2py.exe` (CLI + local web UI).
- Migration is only "successful" after validation; unverified items are listed explicitly.

## Pipeline
```
workflow.json
  │ Parser ─ serde raw models (tolerant of n8n export variants)
  ▼
AST  (WorkflowNode, WorkflowConnection, WorkflowParameter, WorkflowExpression,
      WorkflowTrigger, WorkflowSettings)
  │ Expression lexer+parser ({{ }} → tokens → expr AST)
  │ Symbol table · Semantic analyzer (diagnostics; legitimate loops allowed)
  ▼
IR v1  (target-independent, versioned, validated, JSON-serializable)
  │ Analysis: CFG · data-flow · types · dependencies  (petgraph)
  │ Optimization passes (disable with --no-opt)
  ▼
Optimized IR
  │ Backend: converter registry → internal Python syntax tree → printer → py_compile check
  │ Project generator (only required modules; requirements.txt; .env.example)
  ▼
Generated project ─► Validation (syntax, imports, ruff, mypy, pytest — sandboxed)
                  ─► Equivalence (pinData / fixtures; optional live n8n)
                  ─► Rule-based repair loop (bounded retries, logged)
  ▼
out_dir/ (+ .zip) + migration_report.json
```

## Application data flow
```
React UI ──upload──► axum server (127.0.0.1) ──► CompilerPipeline job (tokio)
   ▲ SSE /jobs/{id}/events ◄── stage events: parse, semantic, ir, analysis, optimize,
   │                            codegen, validate, repair, package
   └── GET /jobs/{id}/code | report | tests | download
CompilerPipeline ──► Sandbox runner (subprocess, temp dir, scrubbed env, no network,
                     time/memory limits via Windows Job object / POSIX rlimit)
```

## Repository layout
| Path | Responsibility |
|---|---|
| `src/frontend/` | parser, expression lexer/parser, AST types, symbol table, semantic analyzer |
| `src/ir/` | IR schema, builder, validator, serialization, version migrations |
| `src/analysis/` | CFG, data-flow, type, dependency analysis (petgraph) |
| `src/optimize/` | behaviour-preserving passes + pass manager |
| `src/backend/` | converter registry, converters, Python syntax tree + printer, project generator |
| `runtime_py/` | Python runtime embedded in the exe and copied into generated projects |
| `src/jsxlate/` | deterministic JS-subset → Python translator (Code node, complex expressions) |
| `src/validate/` | static checks, sandbox driver, test generation, equivalence |
| `src/repair/` | failure localization, rule catalogue, repair loop, history |
| `src/server/`, `web/` | axum UI server and React UI (built and embedded into the exe) |

## Architectural decisions
See `docs/decisions/`. Key: ADR-001 no AI; ADR-002 IR as the only codegen input;
ADR-003 generated code = per-node modules + shared runtime engine; ADR-004 single exe; ADR-005 compiler in Rust.
