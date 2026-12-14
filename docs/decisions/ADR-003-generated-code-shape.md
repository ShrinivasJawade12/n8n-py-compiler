# ADR-003: Generated code = per-node modules + shared runtime engine
Status: accepted. Each node becomes `nodes/<category>/<slug>.py` with `async def run(ctx, inputs)`.
`workflows/workflow.py` declares the graph; `runtime/engine.py` executes it with n8n item semantics.
Rationale: faithful semantics (ordering, retries, error outputs, loops) in one tested engine
instead of re-emitting control flow per workflow; readable node code.
