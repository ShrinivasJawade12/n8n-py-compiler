//! JavaScript → Python translation for Code nodes.
//!
//! Phase 5 supports bodies that consist of a single `return <expression>;` (the expression
//! subset of the expression parser). Statement-level translation is Phase 6.

pub mod ast;
pub mod lexer;
pub mod parser;
pub mod translate;

use crate::frontend::expr_parser::{parse_expr, Expr};

/// Parse a Code-node body of the form `return <expression>;` (comments allowed).
pub fn single_return(src: &str) -> Result<Expr, String> {
    let body = strip_comments(src);
    let t = body.trim();
    let rest = t
        .strip_prefix("return")
        .filter(|r| r.starts_with(|c: char| c.is_whitespace() || c == '(' || c == '[' || c == '{'))
        .ok_or_else(|| "Code node JavaScript with statements is not supported yet (only `return <expression>;`)".to_string())?;
    let e = parse_expr(rest.trim()).map_err(|e| format!("Code node JavaScript is outside the supported subset: {}", e.message))?;
    if matches!(e, Expr::Opaque { .. }) {
        return Err("Code node JavaScript is outside the supported subset".into());
    }
    Ok(e)
}

/// Remove `//` and `/* */` comments outside string literals (leading/trailing only matter here).
fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let b: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            out.push(c);
            if c == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' || c == '`' {
            quote = Some(c);
            out.push(c);
            i += 1;
        } else if c == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            out.push(' ');
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Translation check used by the corpus survey (no code is kept).
pub fn survey_translate(src: &str) -> Result<(), String> {
    translate::translate(src, translate::Mode::AllItems).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_return_forms() {
        assert!(single_return("return [1,2].map(n => ({ json: { n } }));").is_ok());
        assert!(single_return("// make items\nreturn $input.all(); // done").is_ok());
        assert!(single_return("const x = 1;\nreturn x;").is_err());
        assert!(single_return("returnx").is_err());
        assert!(single_return("return 'a // not a comment';").is_ok());
    }
}
