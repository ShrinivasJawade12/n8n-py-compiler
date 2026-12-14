//! A1: Pratt parser for the JavaScript subset used inside n8n expressions,
//! plus reference extraction (`$json`, `$node[...]`, `$('X')`, `$env`, ...).
use super::expr_lexer::{tokenize, LexError, TemplateChunk, Tok, Token};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Expr {
    Num {
        v: f64,
    },
    Str {
        v: String,
    },
    Bool {
        v: bool,
    },
    Null,
    Undefined,
    Ident {
        name: String,
    },
    Template {
        parts: Vec<TplPart>,
    },
    Array {
        items: Vec<Expr>,
    },
    Object {
        props: Vec<(String, Expr)>,
    },
    Spread {
        expr: Box<Expr>,
    },
    Member {
        obj: Box<Expr>,
        prop: String,
        optional: bool,
    },
    Index {
        obj: Box<Expr>,
        index: Box<Expr>,
        optional: bool,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        optional: bool,
    },
    New {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Unary {
        op: String,
        expr: Box<Expr>,
    },
    Binary {
        op: String,
        l: Box<Expr>,
        r: Box<Expr>,
    },
    Cond {
        test: Box<Expr>,
        cons: Box<Expr>,
        alt: Box<Expr>,
    },
    Arrow {
        params: Vec<String>,
        body: Box<Expr>,
    },
    /// Construct outside the supported subset (e.g. statement blocks). Kept verbatim.
    Opaque {
        src: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum TplPart {
    Str { v: String },
    Expr { e: Expr },
}

pub type ParseError = LexError;

pub fn parse_expr(src: &str) -> Result<Expr, ParseError> {
    parse_at_depth(src, 0)
}

fn parse_at_depth(src: &str, depth: usize) -> Result<Expr, ParseError> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, i: 0, src, depth };
    let e = p.expr()?;
    p.eat(";");
    match &p.peek().tok {
        Tok::Eof => Ok(e),
        _ => Err(p.err("unexpected trailing tokens")),
    }
}

struct Parser<'a> {
    toks: Vec<Token>,
    i: usize,
    src: &'a str,
    depth: usize,
}

/// Guards against stack overflow on adversarial input (the compiler runs as a server too).
const MAX_DEPTH: usize = 128;

fn infix(op: &str) -> Option<(u8, bool)> {
    // (precedence, right-assoc)
    Some(match op {
        "??" => (1, false),
        "||" => (2, false),
        "&&" => (3, false),
        "==" | "!=" | "===" | "!==" => (6, false),
        "<" | ">" | "<=" | ">=" | "in" | "instanceof" => (7, false),
        "+" | "-" => (9, false),
        "*" | "/" | "%" => (10, false),
        "**" => (11, true),
        _ => return None,
    })
}

impl Parser<'_> {
    fn peek(&self) -> &Token {
        &self.toks[self.i]
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].tok
    }
    fn next(&mut self) -> Token {
        let t = self.toks[self.i].clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn is(&self, p: &str) -> bool {
        matches!(&self.peek().tok, Tok::Punct(x) if *x == p)
    }
    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, p: &str) -> Result<(), ParseError> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(self.err(&format!("expected '{p}'")))
        }
    }
    fn err(&self, m: &str) -> ParseError {
        LexError { message: m.into(), pos: self.peek().pos }
    }

    fn expr(&mut self) -> Result<Expr, ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("expression nested too deeply"));
        }
        let r = self.expr_inner();
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self) -> Result<Expr, ParseError> {
        if let Some(a) = self.try_arrow()? {
            return Ok(a);
        }
        let test = self.binary(0)?;
        if self.eat("?") {
            let cons = self.expr()?;
            self.expect(":")?;
            let alt = self.expr()?;
            return Ok(Expr::Cond { test: test.into(), cons: cons.into(), alt: alt.into() });
        }
        Ok(test)
    }

    fn try_arrow(&mut self) -> Result<Option<Expr>, ParseError> {
        let params: Vec<String>;
        let start = self.i;
        if let Tok::Ident(n) = &self.peek().tok {
            if matches!(self.peek_at(1), Tok::Punct("=>")) {
                params = vec![n.clone()];
                self.i += 2;
            } else {
                return Ok(None);
            }
        } else if self.is("(") {
            let mut j = 1;
            let mut ps = Vec::new();
            if !matches!(self.peek_at(j), Tok::Punct(")")) {
                loop {
                    let Tok::Ident(n) = self.peek_at(j) else { return Ok(None) };
                    ps.push(n.clone());
                    j += 1;
                    match self.peek_at(j) {
                        Tok::Punct(",") => j += 1,
                        Tok::Punct(")") => break,
                        _ => return Ok(None),
                    }
                }
            }
            if !matches!(self.peek_at(j + 1), Tok::Punct("=>")) {
                return Ok(None);
            }
            params = ps;
            self.i += j + 2;
        } else {
            return Ok(None);
        }
        let _ = start;
        let body = if self.is("{") {
            // Statement body: outside the expression subset; capture verbatim.
            let open = self.peek().pos;
            let mut depth = 0;
            loop {
                let t = self.next();
                match t.tok {
                    Tok::Punct("{") => depth += 1,
                    Tok::Punct("}") => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    Tok::Eof => return Err(self.err("unterminated arrow body")),
                    _ => {}
                }
            }
            let close = self.toks[self.i - 1].pos + 1;
            Expr::Opaque { src: self.src[open..close].to_string() }
        } else {
            self.expr()?
        };
        Ok(Some(Expr::Arrow { params, body: body.into() }))
    }

    fn binary(&mut self, min: u8) -> Result<Expr, ParseError> {
        Ok(self.binary_top(min)?.0)
    }

    /// Returns the expression and the operator at its top if that operator was combined here
    /// without parentheses (needed for JS's ban on mixing `??` with `||`/`&&`).
    fn binary_top(&mut self, min: u8) -> Result<(Expr, Option<String>), ParseError> {
        let mut l = self.unary()?;
        let mut top: Option<String> = None;
        loop {
            let op = match &self.peek().tok {
                Tok::Punct(p) => p.to_string(),
                Tok::Ident(w) if w == "in" || w == "instanceof" => w.clone(),
                _ => break,
            };
            let Some((prec, right)) = infix(&op) else { break };
            if prec < min {
                break;
            }
            self.next();
            let (r, r_top) = self.binary_top(if right { prec } else { prec + 1 })?;
            let logical = |o: &Option<String>| matches!(o.as_deref(), Some("||" | "&&"));
            if op == "??" && (logical(&top) || logical(&r_top)) || (op == "||" || op == "&&") && r_top.as_deref() == Some("??") {
                return Err(self.err("cannot mix '??' with '||' or '&&' without parentheses"));
            }
            l = Expr::Binary { op: op.clone(), l: l.into(), r: r.into() };
            top = Some(op);
        }
        Ok((l, top))
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("expression nested too deeply"));
        }
        let r = self.unary_inner();
        self.depth -= 1;
        r
    }

    fn unary_inner(&mut self) -> Result<Expr, ParseError> {
        let op = match &self.peek().tok {
            Tok::Punct(p @ ("!" | "-" | "+")) => Some(p.to_string()),
            Tok::Ident(w) if w == "typeof" || w == "void" => Some(w.clone()),
            _ => None,
        };
        if let Some(op) = op {
            self.next();
            let e = self.unary()?;
            // JS: a unary expression cannot be the left operand of `**` (`-2 ** 2` is a SyntaxError).
            if self.is("**") {
                return Err(self.err("unary operator before '**' needs parentheses"));
            }
            return Ok(Expr::Unary { op, expr: e.into() });
        }
        self.postfix()
    }

    fn args(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut a = Vec::new();
        while !self.is(")") {
            a.push(self.item()?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok(a)
    }

    fn item(&mut self) -> Result<Expr, ParseError> {
        if self.eat("...") {
            return Ok(Expr::Spread { expr: self.expr()?.into() });
        }
        self.expr()
    }

    fn prop_name(&mut self) -> Result<String, ParseError> {
        match self.next().tok {
            Tok::Ident(n) => Ok(n),
            _ => Err(self.err("expected property name")),
        }
    }

    fn postfix(&mut self) -> Result<Expr, ParseError> {
        let mut e = self.primary()?;
        loop {
            if self.eat(".") {
                e = Expr::Member { obj: e.into(), prop: self.prop_name()?, optional: false };
            } else if self.eat("?.") {
                if self.eat("[") {
                    let ix = self.expr()?;
                    self.expect("]")?;
                    e = Expr::Index { obj: e.into(), index: ix.into(), optional: true };
                } else if self.eat("(") {
                    e = Expr::Call { callee: e.into(), args: self.args()?, optional: true };
                } else {
                    e = Expr::Member { obj: e.into(), prop: self.prop_name()?, optional: true };
                }
            } else if self.eat("[") {
                let ix = self.expr()?;
                self.expect("]")?;
                e = Expr::Index { obj: e.into(), index: ix.into(), optional: false };
            } else if self.eat("(") {
                e = Expr::Call { callee: e.into(), args: self.args()?, optional: false };
            } else {
                return Ok(e);
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        let t = self.next();
        Ok(match t.tok {
            Tok::Num(v) => Expr::Num { v },
            Tok::Str(v) => Expr::Str { v },
            Tok::Template(chunks) => {
                let mut parts = Vec::new();
                for c in chunks {
                    parts.push(match c {
                        TemplateChunk::Str(v) => TplPart::Str { v },
                        TemplateChunk::Code(src) => TplPart::Expr { e: parse_at_depth(&src, self.depth + 8)? },
                    });
                }
                Expr::Template { parts }
            }
            Tok::Ident(n) => match n.as_str() {
                "true" => Expr::Bool { v: true },
                "false" => Expr::Bool { v: false },
                "null" => Expr::Null,
                "undefined" => Expr::Undefined,
                "new" => {
                    self.depth += 1;
                    if self.depth > MAX_DEPTH {
                        return Err(self.err("expression nested too deeply"));
                    }
                    let callee = self.primary();
                    self.depth -= 1;
                    let callee = callee?;
                    let callee = self.member_chain(callee)?;
                    let args = if self.eat("(") { self.args()? } else { vec![] };
                    Expr::New { callee: callee.into(), args }
                }
                "function" | "let" | "const" | "var" | "return" | "if" | "for" | "while" => {
                    return Err(LexError { message: format!("statement '{n}' not allowed in expression"), pos: t.pos })
                }
                _ => Expr::Ident { name: n },
            },
            Tok::Punct("(") => {
                let e = self.expr()?;
                self.expect(")")?;
                e
            }
            Tok::Punct("[") => {
                let mut items = Vec::new();
                while !self.is("]") {
                    items.push(self.item()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect("]")?;
                Expr::Array { items }
            }
            Tok::Punct("{") => {
                let mut props = Vec::new();
                while !self.is("}") {
                    if self.eat("...") {
                        props.push(("...".to_string(), self.expr()?));
                    } else {
                        let key = match self.next().tok {
                            Tok::Ident(n) | Tok::Str(n) => n,
                            Tok::Num(v) => fmt_num(v),
                            _ => return Err(self.err("expected object key")),
                        };
                        let val = if self.eat(":") { self.expr()? } else { Expr::Ident { name: key.clone() } };
                        props.push((key, val));
                    }
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect("}")?;
                Expr::Object { props }
            }
            _ => return Err(LexError { message: "unexpected token".into(), pos: t.pos }),
        })
    }

    fn member_chain(&mut self, mut e: Expr) -> Result<Expr, ParseError> {
        while self.eat(".") {
            e = Expr::Member { obj: e.into(), prop: self.prop_name()?, optional: false };
        }
        Ok(e)
    }
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        v.to_string()
    }
}

/// Facts extracted from an expression, used by symbol table / semantic / data-flow passes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ExprInfo {
    /// Names of other nodes referenced (`$node["X"]`, `$('X')`, `$items("X")`).
    pub node_refs: BTreeSet<String>,
    /// Static field paths read from the current item (`$json.a.b` → "a.b").
    pub json_paths: BTreeSet<String>,
    pub env_vars: BTreeSet<String>,
    /// Uses the current input item (`$json`, `$input`, `$binary`, `$itemIndex`).
    pub uses_item: bool,
    /// Depends on time, randomness, environment or execution context.
    pub impure: bool,
    /// Contains constructs outside the supported subset.
    pub has_opaque: bool,
    /// Every free `$identifier` used.
    pub dollar_vars: BTreeSet<String>,
}

pub fn analyze(e: &Expr) -> ExprInfo {
    let mut info = ExprInfo::default();
    walk(e, &mut info, false);
    info
}

fn str_lit(e: &Expr) -> Option<&str> {
    match e {
        Expr::Str { v } => Some(v),
        Expr::Template { parts } if parts.len() == 1 => match &parts[0] {
            TplPart::Str { v } => Some(v),
            TplPart::Expr { .. } => None,
        },
        _ => None,
    }
}

fn static_path(e: &Expr, out: &mut Vec<String>) -> Option<String> {
    match e {
        Expr::Ident { name } => Some(name.clone()),
        Expr::Member { obj, prop, .. } => {
            let b = static_path(obj, out)?;
            out.push(prop.clone());
            Some(b)
        }
        Expr::Index { obj, index, .. } => {
            let b = static_path(obj, out)?;
            match index.as_ref() {
                Expr::Str { v } => out.push(v.clone()),
                Expr::Num { v } => out.push(fmt_num(*v)),
                _ => return None,
            }
            Some(b)
        }
        _ => None,
    }
}

/// `in_chain`: `e` is the object of an enclosing member/index access whose full path was
/// already recorded, so its own (prefix) path must not be recorded again.
fn walk(e: &Expr, info: &mut ExprInfo, in_chain: bool) {
    let mut path = Vec::new();
    let base = if in_chain { None } else { static_path(e, &mut path) };
    if let Some(base) = base {
        match base.as_str() {
            "$json" if !path.is_empty() => {
                info.json_paths.insert(path.join("."));
            }
            "$env" | "$vars" if !path.is_empty() => {
                info.env_vars.insert(path[0].clone());
            }
            "$node" if !path.is_empty() => {
                info.node_refs.insert(path[0].clone());
            }
            _ => {}
        }
    }
    match e {
        Expr::Ident { name } if name.starts_with('$') => {
            info.dollar_vars.insert(name.clone());
            match name.as_str() {
                "$json" | "$input" | "$binary" | "$itemIndex" | "$position" => info.uses_item = true,
                "$now" | "$today" | "$env" | "$vars" | "$execution" | "$runIndex" | "$workflow" | "$prevNode" | "$secrets" => {
                    info.impure = true
                }
                _ => {}
            }
        }
        Expr::Ident { name } if name == "Date" => info.impure = true,
        Expr::Call { callee, args, .. } => {
            if let Expr::Ident { name } = callee.as_ref() {
                if name == "$" || name == "$items" {
                    if let Some(n) = args.first().and_then(str_lit) {
                        info.node_refs.insert(n.to_string());
                    }
                }
            }
            if let Expr::Member { obj, prop, .. } = callee.as_ref() {
                if prop == "random" && matches!(obj.as_ref(), Expr::Ident { name } if name == "Math") {
                    info.impure = true;
                }
            }
            walk(callee, info, false);
            args.iter().for_each(|a| walk(a, info, false));
        }
        Expr::Index { obj, index, .. } => {
            walk(obj, info, matches!(index.as_ref(), Expr::Str { .. } | Expr::Num { .. }));
            walk(index, info, false);
        }
        Expr::Member { obj, .. } => walk(obj, info, true),
        Expr::New { callee, args } => {
            walk(callee, info, false);
            args.iter().for_each(|a| walk(a, info, false));
        }
        Expr::Template { parts } => parts.iter().for_each(|p| {
            if let TplPart::Expr { e } = p {
                walk(e, info, false)
            }
        }),
        Expr::Array { items } => items.iter().for_each(|x| walk(x, info, false)),
        Expr::Object { props } => props.iter().for_each(|(_, x)| walk(x, info, false)),
        Expr::Spread { expr } | Expr::Unary { expr, .. } => walk(expr, info, false),
        Expr::Binary { l, r, .. } => {
            walk(l, info, false);
            walk(r, info, false);
        }
        Expr::Cond { test, cons, alt } => {
            walk(test, info, false);
            walk(cons, info, false);
            walk(alt, info, false);
        }
        Expr::Arrow { body, .. } => walk(body, info, false),
        Expr::Opaque { .. } => info.has_opaque = true,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Expr {
        parse_expr(s).unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    #[test]
    fn precedence() {
        let e = p("1 + 2 * 3");
        assert!(matches!(e, Expr::Binary { ref op, .. } if op == "+"));
        let e = p("a ?? (b || c)");
        assert!(matches!(e, Expr::Binary { ref op, .. } if op == "??"));
        let e = p("2 ** 3 ** 2");
        assert!(matches!(e, Expr::Binary { ref op, ref r, .. } if op == "**" && matches!(**r, Expr::Binary{..})));
    }

    #[test]
    fn corpus_parses() {
        for s in [
            "$json.name",
            "$json.body.amount",
            "$json['first name']",
            "$node[\"Get Orders\"].json.items[0].id",
            "$('Make Items').all().length",
            "$('X').item.json.email",
            "$input.first().json",
            "$now.minus({hours: 1}).toISO()",
            "$json.n % 2",
            "$json.tags?.map(t => t.toUpperCase()).join(', ')",
            "$json.items.filter((x, i) => x.ok && i < 3)",
            "`id-${$json.id}`",
            "$json.a ? 'yes' : 'no'",
            "new Date().getTime()",
            "{ ...$json, extra: true }",
            "[...$json.a, 1]",
            "typeof $json.x === 'string'",
            "!$json.done",
            "Math.round($json.price * 100) / 100",
            "$env.API_BASE + '/v1'",
            "$items('Lookup', 0, 0)",
        ] {
            p(s);
        }
    }

    #[test]
    fn statements_rejected() {
        assert!(parse_expr("let x = 1").is_err());
        assert!(parse_expr("1 +").is_err());
    }

    #[test]
    fn block_arrow_is_opaque() {
        let info = analyze(&p("$json.a.map(x => { return x * 2 })"));
        assert!(info.has_opaque);
    }

    #[test]
    fn json_paths_have_no_prefixes() {
        let i = analyze(&p("$json.a.b.c + $json['x'].y + $json[$json.k]"));
        assert_eq!(i.json_paths.iter().cloned().collect::<Vec<_>>(), vec!["a.b.c", "k", "x.y"]);
    }

    #[test]
    fn js_syntax_errors_rejected() {
        assert!(parse_expr("-2 ** 2").is_err());
        assert!(parse_expr("(-2) ** 2").is_ok());
        assert!(parse_expr("2 ** -2").is_ok());
        assert!(parse_expr("1 || 2 ?? 3").is_err());
        assert!(parse_expr("1 ?? 2 && 3").is_err());
        assert!(parse_expr("(1 || 2) ?? 3").is_ok());
        assert!(parse_expr("1 ?? (2 || 3)").is_ok());
        assert!(parse_expr("a && b || c").is_ok());
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        for s in [
            "typeof ".repeat(30000) + "1",
            "new ".repeat(30000) + "x",
            "`${".repeat(3000) + "1" + &"}`".repeat(3000),
            "[".repeat(5000) + &"]".repeat(5000),
        ] {
            let r = std::thread::Builder::new().stack_size(1 << 20).spawn(move || parse_expr(&s).is_err()).unwrap().join();
            assert_eq!(r.ok(), Some(true), "must return an error, not overflow");
        }
        let deep = "(".repeat(5000) + "1" + &")".repeat(5000);
        assert!(parse_expr(&deep).is_err());
        assert!(parse_expr(&"!".repeat(5000)).is_err());
        let ok = "(".repeat(50) + "1" + &")".repeat(50);
        assert!(parse_expr(&ok).is_ok());
    }

    #[test]
    fn references() {
        let i = analyze(&p("$('Make Items').all().length + $node[\"Get\"].json.x + $json.a.b"));
        assert_eq!(i.node_refs.iter().cloned().collect::<Vec<_>>(), vec!["Get", "Make Items"]);
        assert!(i.json_paths.contains("a.b"));
        assert!(i.uses_item && !i.impure);
        let i = analyze(&p("$now.toISO() + $env.KEY"));
        assert!(i.impure);
        assert!(i.env_vars.contains("KEY"));
        assert!(analyze(&p("Math.random()")).impure);
    }
}
