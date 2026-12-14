# ADR-007: IR v1 design (Phase 3)
Status: accepted (2026-12-14).
- **Language-neutral.** IR nodes carry an `op` (`http.request`, `flow.if`, ...), port labels,
  policies and typed values. Expressions are stored as the frontend's JS-subset expression tree,
  which is independent of Python; each backend translates it.
- **Stable ids.** `id` = unique `[a-z0-9_]` slug of the node name (`By Status` → `by_status`,
  collisions get `_2`, leading digits get `n_`). The n8n id is kept in `source.n8n_id`; the
  name is kept because expressions reference nodes by name.
- **Ports are resolved here.** IF → `true,false`; Switch v3 → one per rule (`outputKey` label)
  plus `fallback`; Switch v1/2 → 4; Loop v3 → `done,loop`; Filter → `kept`(+`discarded`);
  Merge → `numberInputs` (default 2); triggers have 0 inputs; `continueErrorOutput` appends
  `error`. A connection beyond the declared ports widens it and warns (IR101/IR102).
- **Values:** `const | expr | template | secret | opaque | list | map`. `expr` = exactly one
  `{{ }}` (keeps its type); `template` = string result. `opaque` must be reported, never guessed.
- **No secrets in IR.** Credentials become references (`CRED_<TYPE>_<NAME>` env prefixes).
  Literal secrets (secret-like parameter names, `Bearer …`, `sk-…`, `ghp_…`, `xox…`) are
  replaced by `secret` references to `SECRET_<NODE>_<PATH>` env vars (IR110); validator V011
  rejects any that remain.
- **Versioning.** `ir_version` is semver. `migrations::migrate` upgrades older majors step by
  step (table empty for v1) and rejects newer majors. Loading always migrates then validates.
- **Determinism.** Same input + compiler version ⇒ byte-identical IR JSON (tested).
- Validator rules: V001 version, V002–V004 ids/names, V005–V006 op/kind, V007–V008 ports,
  V009–V011 credentials/secrets, V020–V022 edges, V030–V031 triggers, V040 pin data.
