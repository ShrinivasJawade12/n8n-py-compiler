# ADR-005: Compiler implemented in Rust
Status: accepted (2026-12-14), at the product owner's request. The compiler (parser, expression
lexer/parser, IR, analysis, optimization, codegen, validation driver, repair, local UI server)
is Rust. The *output* is still a Python project.
Mappings: Pydantic → serde + typed structs with explicit validation; NetworkX → petgraph;
Python `ast` → an internal Python syntax tree (`backend::pyast`) with a deterministic printer,
checked by running `python -m py_compile` on output; FastAPI (UI server) → axum + tokio; CLI → clap;
PyInstaller → native release build. pytest/ruff/mypy are still used on the *generated* project.
