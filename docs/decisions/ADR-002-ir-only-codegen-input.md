# ADR-002: IR is the only input to code generation
Status: accepted. The backend never reads raw n8n JSON. Enables independent analysis/optimization
passes, other backends later, and golden-testing each stage separately.
