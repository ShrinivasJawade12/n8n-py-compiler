//! A1: n8n template splitting and JavaScript-subset tokenizer.
//!
//! A parameter string beginning with `=` is a template: literal text interleaved
//! with `{{ js }}` segments. `}}` inside nested braces or strings does not close a segment.

#[derive(Debug, Clone, PartialEq)]
pub enum Segment {
    Literal(String),
    Code { src: String, offset: usize },
}

#[derive(Debug, Clone, PartialEq)]
pub struct LexError {
    pub message: String,
    pub pos: usize,
}

/// Split the body of an `=`-prefixed parameter into literal / code segments.
pub fn split_template(s: &str) -> Result<Vec<Segment>, LexError> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'{' && b.get(i + 1) == Some(&b'{') {
            if !lit.is_empty() {
                out.push(Segment::Literal(std::mem::take(&mut lit)));
            }
            let start = i + 2;
            let end = find_close(b, start).ok_or(LexError { message: "unterminated '{{'".into(), pos: i })?;
            out.push(Segment::Code { src: s[start..end].to_string(), offset: start });
            i = end + 2;
        } else {
            let ch = s[i..].chars().next().unwrap_or('\0');
            lit.push(ch);
            i += ch.len_utf8();
        }
    }
    if !lit.is_empty() {
        out.push(Segment::Literal(lit));
    }
    Ok(out)
}

fn find_close(b: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'{' => depth += 1,
            b'}' if depth > 0 => depth -= 1,
            b'}' if b.get(i + 1) == Some(&b'}') => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub enum TemplateChunk {
    Str(String),
    Code(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    Template(Vec<TemplateChunk>),
    Ident(String),
    Punct(&'static str),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub pos: usize,
}

const PUNCT: &[&str] = &[
    "===", "!==", "...", "**", "?.", "??", "==", "!=", "<=", ">=", "&&", "||", "=>", "+", "-", "*", "/", "%", "<", ">", "!", "?", ":", ".",
    ",", "(", ")", "[", "]", "{", "}", ";", "=",
];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

/// Decode one escape sequence after a backslash (JS string / template "cooked" value).
/// `Ok(None)` = line continuation (produces nothing).
pub(crate) fn read_escape(chars: &[(usize, char)], i: &mut usize) -> Result<Option<char>, &'static str> {
    let Some(&(_, e)) = chars.get(*i) else { return Err("bad escape") };
    *i += 1;
    let hex = |i: &mut usize, n: usize| -> Result<u32, &'static str> {
        let s: String = chars.get(*i..*i + n).ok_or("bad escape")?.iter().map(|x| x.1).collect();
        *i += n;
        u32::from_str_radix(&s, 16).map_err(|_| "bad escape")
    };
    Ok(Some(match e {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        'b' => '\u{8}',
        'f' => '\u{c}',
        'v' => '\u{b}',
        '0' if !chars.get(*i).is_some_and(|x| x.1.is_ascii_digit()) => '\0',
        'x' => char::from_u32(hex(i, 2)?).ok_or("bad escape")?,
        'u' if chars.get(*i).map(|x| x.1) == Some('{') => {
            *i += 1;
            let start = *i;
            while chars.get(*i).is_some_and(|x| x.1 != '}') {
                *i += 1;
            }
            let s: String = chars[start..*i].iter().map(|x| x.1).collect();
            *i += 1;
            char::from_u32(u32::from_str_radix(&s, 16).map_err(|_| "bad escape")?).ok_or("bad escape")?
        }
        'u' => {
            let hi = hex(i, 4)?;
            // Surrogate pair \uD83D\uDE00
            if (0xD800..0xDC00).contains(&hi) && chars.get(*i).map(|x| x.1) == Some('\\') && chars.get(*i + 1).map(|x| x.1) == Some('u') {
                *i += 2;
                let lo = hex(i, 4)?;
                char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF)).ok_or("bad escape")?
            } else {
                char::from_u32(hi).ok_or("unpaired surrogate")?
            }
        }
        '\n' => return Ok(None),
        '\r' => {
            if chars.get(*i).map(|x| x.1) == Some('\n') {
                *i += 1;
            }
            return Ok(None);
        }
        '1'..='9' | '0' => return Err("octal escapes are not supported"),
        o => o,
    }))
}

pub fn tokenize(src: &str) -> Result<Vec<Token>, LexError> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    let err = |m: &str, p: usize| LexError { message: m.into(), pos: p };
    while i < chars.len() {
        let (pos, c) = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && chars.get(i + 1).map(|x| x.1) == Some('/') {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1).map(|x| x.1) == Some('*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i].1 == '*' && chars[i + 1].1 == '/') {
                i += 1;
            }
            if i + 1 >= chars.len() {
                return Err(err("unterminated comment", pos));
            }
            i += 2;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|x| x.1.is_ascii_digit())) {
            let start = i;
            while i < chars.len() {
                let ch = chars[i].1;
                let prev = if i > start { chars[i - 1].1 } else { ' ' };
                let exp_sign = (ch == '+' || ch == '-') && (prev == 'e' || prev == 'E') && !chars[start..i].iter().any(|x| x.1 == 'x');
                if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || exp_sign {
                    i += 1;
                } else {
                    break;
                }
            }
            let text: String = chars[start..i].iter().map(|x| x.1).filter(|c| *c != '_').collect();
            let n = if let Some(h) = text.strip_prefix("0x") {
                i64::from_str_radix(h, 16).map(|v| v as f64).ok()
            } else {
                text.parse::<f64>().ok()
            };
            let n = n.filter(|v| v.is_finite()).ok_or_else(|| err("bad number", pos))?;
            toks.push(Token { tok: Tok::Num(n), pos });
            continue;
        }
        if is_ident_start(c) {
            let start = i;
            while i < chars.len() && (is_ident_start(chars[i].1) || chars[i].1.is_ascii_digit()) {
                i += 1;
            }
            toks.push(Token { tok: Tok::Ident(chars[start..i].iter().map(|x| x.1).collect()), pos });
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
                if ch == '\\' {
                    if let Some(e) = read_escape(&chars, &mut i).map_err(|m| err(m, pos))? {
                        s.push(e);
                    }
                } else {
                    s.push(ch);
                }
            }
            toks.push(Token { tok: Tok::Str(s), pos });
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
                            parts.push(TemplateChunk::Str(std::mem::take(&mut s)));
                        }
                        let mut depth = 0;
                        let mut code = String::new();
                        loop {
                            let Some(&(_, ch)) = chars.get(i) else { return Err(err("unterminated ${", pos)) };
                            i += 1;
                            match ch {
                                '{' => depth += 1,
                                '}' if depth == 0 => break,
                                '}' => depth -= 1,
                                // Copy quoted text verbatim so braces inside it do not count.
                                q @ ('"' | '\'' | '`') => {
                                    code.push(q);
                                    loop {
                                        let Some(&(_, c2)) = chars.get(i) else { return Err(err("unterminated ${", pos)) };
                                        i += 1;
                                        code.push(c2);
                                        if c2 == '\\' {
                                            if let Some(&(_, c3)) = chars.get(i) {
                                                code.push(c3);
                                                i += 1;
                                            }
                                        } else if c2 == q {
                                            break;
                                        }
                                    }
                                    continue;
                                }
                                _ => {}
                            }
                            code.push(ch);
                        }
                        parts.push(TemplateChunk::Code(code));
                    }
                    o => s.push(o),
                }
            }
            if !s.is_empty() {
                parts.push(TemplateChunk::Str(s));
            }
            toks.push(Token { tok: Tok::Template(parts), pos });
            continue;
        }
        let rest = &src[pos..];
        match PUNCT.iter().find(|p| rest.starts_with(**p)) {
            Some(p) => {
                // `a?.5:1` is a ternary, not optional chaining.
                if *p == "?." && rest[2..].starts_with(|c: char| c.is_ascii_digit()) {
                    toks.push(Token { tok: Tok::Punct("?"), pos });
                    i += 1;
                } else {
                    toks.push(Token { tok: Tok::Punct(p), pos });
                    i += p.chars().count();
                }
            }
            None => return Err(err(&format!("unexpected character '{c}'"), pos)),
        }
    }
    toks.push(Token { tok: Tok::Eof, pos: src.len() });
    Ok(toks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_template() {
        let s = split_template("Hi {{ $json.name }}!").unwrap();
        assert_eq!(s.len(), 3);
        assert!(matches!(&s[1], Segment::Code { src, .. } if src.trim() == "$json.name"));
    }

    #[test]
    fn nested_braces_do_not_close() {
        let s = split_template("{{ {a:{b:1}} }}").unwrap();
        assert!(matches!(&s[0], Segment::Code { src, .. } if src.trim() == "{a:{b:1}}"));
        let s = split_template("{{ '}}' }}").unwrap();
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn unterminated() {
        assert!(split_template("x {{ $json").is_err());
    }

    #[test]
    fn tokens() {
        let t = tokenize("$json?.a ?? 'x' === `a${b}c`").unwrap();
        assert_eq!(t[0].tok, Tok::Ident("$json".into()));
        assert_eq!(t[1].tok, Tok::Punct("?."));
        assert!(matches!(t[6].tok, Tok::Template(ref p) if p.len() == 3));
    }

    #[test]
    fn numbers_and_comments() {
        assert_eq!(tokenize("1e-5").unwrap()[0].tok, Tok::Num(1e-5));
        assert_eq!(tokenize("2E+3").unwrap()[0].tok, Tok::Num(2000.0));
        assert_eq!(tokenize("0xff").unwrap()[0].tok, Tok::Num(255.0));
        assert!(tokenize("1e999").is_err(), "non-finite numbers break IR round-trip");
        assert_eq!(tokenize("a /* c */ + b // t").unwrap().len(), 4);
        assert!(tokenize("a /* open").is_err());
    }

    #[test]
    fn escapes() {
        let s = |src: &str| match &tokenize(src).unwrap()[0].tok {
            Tok::Str(v) => v.clone(),
            Tok::Template(p) => format!("{p:?}"),
            t => panic!("{t:?}"),
        };
        assert_eq!(s(r#""\u0041\x41\v\b\u{1F600}\uD83D\uDE00""#), "AA\u{b}\u{8}😀😀");
        assert_eq!(s("'a\\\nb'"), "ab", "line continuation");
        assert_eq!(s(r"`\t${1}`"), r#"[Str("\t"), Code("1")]"#);
        assert_eq!(s(r#"`${"}"}x`"#), r#"[Code("\"}\""), Str("x")]"#);
        assert!(tokenize(r#""\07""#).is_err());
    }

    #[test]
    fn ternary_not_optional_chain() {
        let t = tokenize("a?.5:1").unwrap();
        assert_eq!(t[1].tok, Tok::Punct("?"));
    }
}
