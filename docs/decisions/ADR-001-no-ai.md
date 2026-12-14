# ADR-001: No AI in the compiler
Status: accepted (2026-12-14). The product owner requires complete deterministic automation.
All conversion is done by parsers, converters and rule catalogues. Unconvertible constructs are
reported as unsupported. Consequence: coverage grows by adding converters/rules, not prompts;
output is reproducible byte-for-byte for the same input and compiler version.
