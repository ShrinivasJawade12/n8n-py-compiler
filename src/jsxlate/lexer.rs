//! Tokenizer for full JavaScript (Code nodes). Unlike the `{{ }}` expression lexer it knows
//! regex literals, every operator, comments, and records whether a newline precedes each
//! token (needed for automatic semicolon insertion).

use crate::frontend::expr_lexer::read_escape;

#[derive(Debug, Clone, PartialEq)]
pub enum T {
    Num(f64),
    Str(String),
    /// Template literal: cooked string chunks and raw `${...}` source.
    Tpl(Vec<TplChunk>),
    Regex {
        pattern: String,
        flags: String,
    },
    Ident(String),
    P(&'static str),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TplChunk {
    Str(String),
    Code(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tok {
    pub t: T,
    pub pos: usize,
    /// A line terminator occurs between the previous token and this one.
    pub nl: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JsError {
    pub message: String,
    pub pos: usize,
}

const PUNCT: &[&str] = &[
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=", "<=", ">=", "&&", "||", "??", "?.",
    "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "**", "<<", ">>", "+", "-", "*", "/", "%", "<", ">", "!", "~", "?", ":",
    ".", ",", "(", ")", "[", "]", "{", "}", ";", "=", "&", "|", "^", "@", "#",
];

/// Keywords after which `/` starts a regex rather than a division.
const REGEX_AFTER_KW: &[&str] =
    &["return", "typeof", "case", "do", "else", "in", "of", "instanceof", "new", "delete", "void", "throw", "yield", "await"];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn regex_allowed(prev: Option<&T>) -> bool {
    match prev {
        None => true,
        Some(T::Num(_) | T::Str(_) | T::Tpl(_) | T::Regex { .. }) => false,
        Some(T::Ident(w)) => REGEX_AFTER_KW.contains(&w.as_str()),
        Some(T::P(p)) => !matches!(*p, ")" | "]" | "}" | "++" | "--"),
        Some(T::Eof) => true,
    }
}

pub fn tokenize(src: &str) -> Result<Vec<Tok>, JsError> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let err = |m: &str, pos: usize| JsError { message: m.into(), pos };
    let mut toks: Vec<Tok> = Vec::new();
    let mut i = 0;
    let mut nl = false;
    while i < chars.len() {
        let (pos, c) = chars[i];
        let next = chars.get(i + 1).map(|x| x.1);
        if c == '\n' || c == '\r' || c == '\u{2028}' || c == '\u{2029}' {
            nl = true;
            i += 1;
            continue;
        }
        if c.is_whitespace() || c == '\u{feff}' {
            i += 1;
            continue;
        }
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i].1 != '\n' && chars[i].1 != '\r' {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            i += 2;
            loop {
                let Some(&(_, ch)) = chars.get(i) else { return Err(err("unterminated comment", pos)) };
                if ch == '\n' || ch == '\r' {
                    nl = true;
                }
                if ch == '*' && chars.get(i + 1).map(|x| x.1) == Some('/') {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        let push = |toks: &mut Vec<Tok>, t: T, nl: &mut bool| {
            toks.push(Tok { t, pos, nl: *nl });
            *nl = false;
        };
        if c == '/' && regex_allowed(toks.last().map(|t| &t.t)) {
            i += 1;
            let mut pattern = String::new();
            let mut in_class = false;
            loop {
                let Some(&(_, ch)) = chars.get(i) else { return Err(err("unterminated regex", pos)) };
                if ch == '\n' {
                    return Err(err("unterminated regex", pos));
                }
                i += 1;
                match ch {
                    '\\' => {
                        pattern.push('\\');
                        if let Some(&(_, e)) = chars.get(i) {
                            pattern.push(e);
                            i += 1;
                        }
                    }
                    '[' => {
                        in_class = true;
                        pattern.push(ch);
                    }
                    ']' => {
                        in_class = false;
                        pattern.push(ch);
                    }
                    '/' if !in_class => break,
                    _ => pattern.push(ch),
                }
            }
            let mut flags = String::new();
            while let Some(&(_, f)) = chars.get(i) {
                if f.is_ascii_alphabetic() {
                    flags.push(f);
                    i += 1;
                } else {
                    break;
                }
            }
            push(&mut toks, T::Regex { pattern, flags }, &mut nl);
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && next.is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            let radix = if c == '0' { next.map(|x| x.to_ascii_lowercase()) } else { None };
            if matches!(radix, Some('x' | 'o' | 'b')) {
                i += 2;
                let s = i;
                while i < chars.len() && (chars[i].1.is_ascii_alphanumeric() || chars[i].1 == '_') {
                    i += 1;
                }
                let digits: String = chars[s..i].iter().map(|x| x.1).filter(|c| *c != '_').collect();
                let r = match radix {
                    Some('x') => 16,
                    Some('o') => 8,
                    _ => 2,
                };
                let v = u64::from_str_radix(&digits, r).map_err(|_| err("bad number", pos))?;
                push(&mut toks, T::Num(v as f64), &mut nl);
                continue;
            }
            while i < chars.len() {
                let ch = chars[i].1;
                let prev = if i > start { chars[i - 1].1 } else { ' ' };
                let exp_sign = (ch == '+' || ch == '-') && (prev == 'e' || prev == 'E');
                if ch.is_ascii_digit() || ch == '.' || ch == '_' || ch == 'e' || ch == 'E' || exp_sign {
                    i += 1;
                } else {
                    break;
                }
            }
            if i < chars.len() && chars[i].1 == 'n' {
                return Err(err("BigInt literals are not supported", pos));
            }
            let text: String = chars[start..i].iter().map(|x| x.1).filter(|c| *c != '_').collect();
            let v = text.parse::<f64>().map_err(|_| err("bad number", pos))?;
            push(&mut toks, T::Num(v), &mut nl);
            continue;
        }
        if is_ident_start(c) || c == '\\' {
            if c == '\\' {
                return Err(err("unicode escapes in identifiers are not supported", pos));
            }
            let start = i;
            while i < chars.len()
                && (is_ident_start(chars[i].1) || chars[i].1.is_ascii_digit() || chars[i].1 == '\u{200c}' || chars[i].1 == '\u{200d}')
            {
                i += 1;
            }
            push(&mut toks, T::Ident(chars[start..i].iter().map(|x| x.1).collect()), &mut nl);
            continue;
        }
        if c == '"' || c == '\'' {
            i += 1;
            let mut s = String::new();
            loop {
                let Some(&(_, ch)) = chars.get(i) else { return Err(err("unterminated string", pos)) };
                i += 1;
                if ch == c {
                    break;
                }
                if ch == '\n' {
                    return Err(err("unterminated string", pos));
                }
                if ch == '\\' {
                    if let Some(e) = read_escape(&chars, &mut i).map_err(|m| err(m, pos))? {
                        s.push(e);
                    }
                } else {
                    s.push(ch);
                }
            }
            push(&mut toks, T::Str(s), &mut nl);
            continue;
        }
        if c == '`' {
            i += 1;
            let mut parts = Vec::new();
            let mut s = String::new();
            loop {
                let Some(&(_, ch)) = chars.get(i) else { return Err(err("unterminated template", pos)) };
                i += 1;
                match ch {
                    '`' => break,
                    '\\' => {
                        if let Some(e) = read_escape(&chars, &mut i).map_err(|m| err(m, pos))? {
                            s.push(e);
                        }
                    }
                    '$' if chars.get(i).map(|x| x.1) == Some('{') => {
                        i += 1;
                        if !s.is_empty() {
                            parts.push(TplChunk::Str(std::mem::take(&mut s)));
                        }
                        let code_start = chars.get(i).map_or(src.len(), |x| x.0);
                        let end = skip_braced(&chars, &mut i).ok_or_else(|| err("unterminated ${", pos))?;
                        parts.push(TplChunk::Code(src[code_start..end].to_string()));
                    }
                    o => s.push(o),
                }
            }
            if !s.is_empty() || parts.is_empty() {
                parts.push(TplChunk::Str(s));
            }
            push(&mut toks, T::Tpl(parts), &mut nl);
            continue;
        }
        let rest = &src[pos..];
        match PUNCT.iter().find(|p| rest.starts_with(**p)) {
            Some(p) => {
                // `a?.5:1` is a ternary, not optional chaining.
                if *p == "?." && rest[2..].starts_with(|c: char| c.is_ascii_digit()) {
                    push(&mut toks, T::P("?"), &mut nl);
                    i += 1;
                } else {
                    push(&mut toks, T::P(p), &mut nl);
                    i += p.chars().count();
                }
            }
            None => return Err(err(&format!("unexpected character '{c}'"), pos)),
        }
    }
    toks.push(Tok { t: T::Eof, pos: src.len(), nl: true });
    Ok(toks)
}

/// Skip a `${ ... }` body (already past `${`), honouring nested braces, strings, templates and
/// comments. Returns the byte offset of the closing `}` and leaves `i` after it.
fn skip_braced(chars: &[(usize, char)], i: &mut usize) -> Option<usize> {
    let mut depth = 0usize;
    while let Some(&(p, ch)) = chars.get(*i) {
        *i += 1;
        match ch {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(p),
            '}' => depth -= 1,
            '"' | '\'' => {
                while let Some(&(_, c2)) = chars.get(*i) {
                    *i += 1;
                    if c2 == '\\' {
                        *i += 1;
                    } else if c2 == ch {
                        break;
                    }
                }
            }
            '`' => {
                while let Some(&(_, c2)) = chars.get(*i) {
                    *i += 1;
                    if c2 == '\\' {
                        *i += 1;
                    } else if c2 == '`' {
                        break;
                    } else if c2 == '$' && chars.get(*i).map(|x| x.1) == Some('{') {
                        *i += 1;
                        skip_braced(chars, i)?;
                    }
                }
            }
            '/' if chars.get(*i).map(|x| x.1) == Some('/') => {
                while let Some(&(_, c2)) = chars.get(*i) {
                    if c2 == '\n' {
                        break;
                    }
                    *i += 1;
                }
            }
            '/' if chars.get(*i).map(|x| x.1) == Some('*') => {
                *i += 1;
                while let Some(&(_, c2)) = chars.get(*i) {
                    *i += 1;
                    if c2 == '*' && chars.get(*i).map(|x| x.1) == Some('/') {
                        *i += 1;
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<T> {
        tokenize(s).unwrap().into_iter().map(|t| t.t).collect()
    }

    #[test]
    fn regex_vs_division() {
        assert!(matches!(kinds("x = /a\\/b[/]/gi")[2], T::Regex { ref pattern, ref flags } if pattern == "a\\/b[/]" && flags == "gi"));
        assert_eq!(kinds("a / b / c")[1], T::P("/"));
        assert!(matches!(kinds("return /x/.test(s)")[1], T::Regex { .. }));
        assert_eq!(kinds("(a) / 2")[3], T::P("/"));
    }

    #[test]
    fn newline_flags_and_comments() {
        let t = tokenize("a // c\n/* x\n */ b").unwrap();
        assert!(!t[0].nl || t[0].pos == 0);
        assert!(t[1].nl);
        assert_eq!(t[1].t, T::Ident("b".into()));
    }

    #[test]
    fn template_with_nested_braces() {
        let t = kinds("`a${ {x:'}'}.x }b${`c${d}`}`");
        let T::Tpl(parts) = &t[0] else { panic!() };
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[1], TplChunk::Code(" {x:'}'}.x ".into()));
        assert_eq!(parts[3], TplChunk::Code("`c${d}`".into()));
    }

    #[test]
    fn operators_and_numbers() {
        assert_eq!(kinds("a >>>= 0x1F")[1], T::P(">>>="));
        assert_eq!(kinds("a >>>= 0x1F")[2], T::Num(31.0));
        assert_eq!(kinds("i++ + 1e3")[1], T::P("++"));
        assert_eq!(kinds("i++ + 1e3")[3], T::Num(1000.0));
        assert!(tokenize("10n").is_err());
    }
}
