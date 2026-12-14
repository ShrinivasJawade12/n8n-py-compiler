# Review: spec conformance and prior art (2026-12-14)

## Against the original spec (ChatGPT "n8n to Codebase" prompt)
| Spec item | Status | Note |
|---|---|---|
| Compiler phases A1–A5, IR, analysis, optimization | Done (Phases 1–4) | 52 tests |
| AI agents / LangGraph (spec §8, Phase 6) | Replaced by owner decision | ADR-001: no AI; deterministic translator + rule-based repair |
| Python + Pydantic + NetworkX + AST stack (§13) | Replaced by owner decision | ADR-005: compiler in Rust; output still Python |
| "Build a working end-to-end vertical slice first" | **Not yet** | Phases 1–4 are horizontal. Phase 5 must deliver a runnable slice (manual/webhook → Set → IF → HTTP) before broadening |
| Backend, validation, repair, UI (Phases 5–9) | Pending | |

## Prior art
| Project | IR | Expressions | n8n semantics | Validation |
|---|---|---|---|---|
| opsingh861/nCode (Python, MIT) | Python-statement tree | recursive-descent → Python | items as list[dict]; IF/merge via dominators | py_compile only |
| c4snipes/n8n-transpiler (Python, MIT) | lossless, separate | shared parser, both directions | not documented | round-trip of 10 examples |
| TheDistanceHQ/n8n-to-code (TS, GPL-3) | none documented | compiled to TS | parallel levels (differs from n8n v1) | typecheck |
| francofuji/n8n-to-python-transpiler (Python, GPL-3) | none | not documented | not documented | example script |

None documents pairedItem, v1 ordering, onError or retry semantics, per-version ports,
or equivalence testing against real n8n. Those are this project's differentiators.

## Adopted for Phase 5+
1. Strict by default: compile fails on unsupported nodes unless `--allow-stubs` (stubs raise NotImplementedError).
2. Two output shapes: FastAPI app when the workflow has webhook triggers, plain script otherwise.
3. Pluggable credential providers in the generated runtime: env → gitignored file → chained, plus generated `credentials.example`.
4. Generated code checked with `ruff format` + `py_compile`.
5. Corpus of real exported workflows with round-trip/golden tests.
6. Long-tail nodes: no runtime shim of n8n packages (GPL, Node.js dependency); they stay explicitly unsupported.
