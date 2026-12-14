# ADR-006: Frontend design (Phase 2)
Status: accepted (2026-12-14).
- **Tolerant raw model, strict normalized AST.** `frontend::raw` accepts real export variants
  (one-element array, `{data: ...}` wrapper, missing ids/versions, `null` outputs, legacy
  `continueOnFail`). `frontend::ast` is the only shape later passes see.
- **Expressions never fail the parse.** Anything outside the JS subset becomes `Expr::Opaque`
  plus warning W030; later phases must report such nodes as unsupported, not guess.
- **`single` flag** marks a value that is exactly one `{{ }}`; n8n keeps its JS type then,
  otherwise the template is stringified. Code generation must respect this.
- **Purity is tracked** (`$now`, `$env`, `Date`, `Math.random`, ...) so constant folding in
  Phase 4 can stay behaviour-preserving.
- **Cycles:** through `splitInBatches` → info I040; any other cycle → warning W041; never an error.
- `executionOrder` absent ⇒ legacy, matching n8n's behaviour for old workflows.
- Diagnostic codes: E001 duplicate name, E002 duplicate id, E003/E004 connection to/from unknown
  node, W010 no trigger, W011 unreachable, E012 unknown node referenced, W013 referenced node not
  upstream, I018 disabled, W020 unsupported type, W021 version out of range, I022 integration not
  in priority set, W030 unsupported expression, I040/W041 loops.
