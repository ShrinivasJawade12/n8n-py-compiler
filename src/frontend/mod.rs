//! Compiler frontend: parsing, expression analysis, symbol table, semantic analysis.
pub mod ast;
pub mod catalog;
pub mod expr_lexer;
pub mod expr_parser;
pub mod parser;
pub mod raw;
pub mod semantic;
pub mod symbols;

use crate::diagnostics::Diagnostic;
pub use parser::ParseFailure;

#[derive(Debug)]
pub struct FrontendOutput {
    pub workflow: ast::Workflow,
    pub symbols: symbols::SymbolTable,
    pub diagnostics: Vec<Diagnostic>,
}

/// Run the whole frontend on workflow JSON text.
pub fn run(src: &str) -> Result<FrontendOutput, ParseFailure> {
    let mut diagnostics = Vec::new();
    let workflow = parser::parse_workflow(src, &mut diagnostics)?;
    let symbols = symbols::SymbolTable::build(&workflow, &mut diagnostics);
    semantic::analyze(&workflow, &symbols, &mut diagnostics);
    diagnostics.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.code.cmp(b.code)));
    Ok(FrontendOutput { workflow, symbols, diagnostics })
}
