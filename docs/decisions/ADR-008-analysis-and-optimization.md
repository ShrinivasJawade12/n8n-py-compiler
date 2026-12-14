# ADR-008: Analysis and optimization (Phase 4)
Status: accepted (2026-12-14).

## Analysis (`src/analysis/`)
- **CFG** (petgraph `StableDiGraph`, ports on edges): reachability from triggers, loops (SCCs,
  with loop-capable headers), branch points (>1 output port used), merge points (>1 input port
  or predecessor), simple trigger→sink paths (capped at 256), and a *static* schedule (v1:
  depth-first by output port then canvas y/x; legacy: breadth-first). The schedule is for
  reports only — the runtime engine decides order dynamically (e.g. a loop's `loop` output runs
  before `done`, which the static schedule does not model).
- **Data flow:** per node item reads (`$json` paths), node references, env vars, Set-node writes,
  impurity. Text of Code nodes and opaque expressions is scanned for node names →
  `maybe_referenced` (conservative protection for optimizations).
- **Types:** lattice Unknown/Null/Boolean/Number/String/Array/Object. Only definite conflicts
  warn: T001 operand type ≠ strict n8n condition type; T002 field read that no upstream
  exclusive Set node (v3.3+, `includeOtherFields` off) produces.
- **Branches/flow** (`flow.rs`): per IF/Switch/Filter output status Always/Never/Dynamic/
  Unconnected (constant conditions via `conditions.rs`); *statically unreachable* nodes (only
  reachable through outputs that never fire, F001/F002); merge mode, declared vs connected
  inputs, match fields (M001); loop structure — batch size, loop output returns, done
  connected (L001/L002).
- **Item model** (`items.rs`): each node's item behaviour (Source, OneToOne, Route, Expand,
  Batch, Combine, AllItems, Once, Unknown). Every cross-node expression reference is resolved to
  a node id with its accessor (`.item` paired lookup / positional / meta); `.item` lookups whose
  every path crosses an all-items node (e.g. Code "run once for all items") warn D001.
- **Schema propagation:** output schemas flow forward (Manual: `{}`; Webhook: body/headers/
  query/params; Set; pass-through nodes keep their input schema) to a fixpoint. T002 = field
  read that exhaustive input cannot contain; T003 = I/O incompatibility (Split Out on a missing
  or non-array field, Merge match field missing on an input).
- **Dependencies:** backend-neutral capabilities (`http_client`, `scheduler`, `http_server`,
  `postgres`, …), integrations, external hosts, credentials, secrets, env vars, unsupported
  nodes and implicit (expression-only) node dependencies.

## Optimization (`src/optimize/`)
Passes iterate to a fixpoint (≤4 rounds); `extract_helpers` runs last. After every pass the IR
is validated and the pass is rolled back if it produced invalid IR. `--no-opt` disables all,
`--skip-pass <name>` disables one. Applied passes are recorded in `IrWorkflow.optimizations`.

| Pass | Behaviour-preservation argument |
|---|---|
| expr_simplify | folds only literal-only subtrees; `&&`/`||`/`??`/`?:` with constant left/test pick the branch JS would evaluate |
| const_fold | literal expressions → constants; template parts → text only where JS `String()` and Rust formatting provably agree (no null/undefined, no exponent forms, no non-finite numbers) |
| const_branch | IF/Filter (v2 conditions) whose operands are all constants and types match strictly → rewired to the always-taken output |
| disabled_elision / noop_elision | disabled nodes and No-Ops forward input to output 0 unchanged |
| redundant_ops | identity Edit Fields (keep all, assign nothing, no options) and a pure Filter directly after an identical Filter are bypassed |
| dead_nodes | removes nodes unreachable from any trigger and not referenced |
| prune_dependencies (final, also with `--no-opt`) | drops credentials, secrets, pin data and shared expressions no remaining node uses; records the minimal `requirements` capability set so only needed runtime modules/packages are generated |
| extract_helpers | annotation only (`shared_exprs`), no node changes |

Graph rewrites (`util::bypass`) refuse when the node is referenced (even possibly), pinned,
has `alwaysOutputData`/`executeOnce`, has ≠1 input, is a sink (would change the last executed
node, which webhook `lastNode` responses expose), when a predecessor output also feeds other
nodes (would change v1 sibling order), or when the rewrite would create a duplicate edge
(would change how often a node runs). The Code node's program text is never rewritten.

IR schema → 1.2.0 (adds optional `shared_exprs`, `optimizations`, `requirements`; 1.0/1.1 documents still load).

"Safe execution graph optimization" = the graph-rewriting passes above (constant branches,
elisions, redundant ops, dead nodes) under the `bypass` safety rules.
