//! Recursive-descent parser for Code-node JavaScript (ES2020 subset). Classes, generators,
//! getters/setters and modules parse to explicit "unsupported" nodes or errors, so the
//! translator can report them instead of guessing.

use super::ast::*;
use super::lexer::{tokenize, JsError, Tok, TplChunk, T};
use std::rc::Rc;

const MAX_DEPTH: usize = 200;

pub fn parse_program(src: &str) -> Result<Vec<S>, JsError> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, i: 0, depth: 0, no_in: false };
    let mut out = Vec::new();
    while !p.at_eof() {
        out.push(p.stmt()?);
    }
    Ok(out)
}

/// Parse a single expression (template `${}` chunks).
fn parse_expression(src: &str, depth: usize) -> Result<E, JsError> {
    let toks = tokenize(src)?;
    let mut p = Parser { toks, i: 0, depth, no_in: false };
    let e = p.expr()?;
    if !p.at_eof() {
        return Err(p.err("unexpected token in template expression"));
    }
    Ok(e)
}

struct Parser {
    toks: Vec<Tok>,
    i: usize,
    depth: usize,
    no_in: bool,
}

fn infix(op: &str) -> Option<(u8, bool)> {
    Some(match op {
        "??" => (1, false),
        "||" => (2, false),
        "&&" => (3, false),
        "|" => (4, false),
        "^" => (5, false),
        "&" => (6, false),
        "==" | "!=" | "===" | "!==" => (7, false),
        "<" | ">" | "<=" | ">=" | "in" | "instanceof" => (8, false),
        "<<" | ">>" | ">>>" => (9, false),
        "+" | "-" => (10, false),
        "*" | "/" | "%" => (11, false),
        "**" => (12, true),
        _ => return None,
    })
}

const ASSIGN_OPS: &[&str] = &["=", "+=", "-=", "*=", "/=", "%=", "**=", "<<=", ">>=", ">>>=", "&=", "|=", "^=", "&&=", "||=", "??="];

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.i]
    }
    fn peek_t(&self, n: usize) -> &T {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].t
    }
    fn tok_at(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)]
    }
    fn at_eof(&self) -> bool {
        matches!(self.peek().t, T::Eof)
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.i].clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn is(&self, p: &str) -> bool {
        matches!(&self.peek().t, T::P(x) if *x == p)
    }
    fn is_kw(&self, w: &str) -> bool {
        matches!(&self.peek().t, T::Ident(x) if x == w)
    }
    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.next();
            true
        } else {
            false
        }
    }
    fn eat_kw(&mut self, w: &str) -> bool {
        if self.is_kw(w) {
            self.next();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, p: &str) -> Result<(), JsError> {
        if self.eat(p) {
            Ok(())
        } else {
            Err(self.err(&format!("expected '{p}'")))
        }
    }
    fn err(&self, m: &str) -> JsError {
        JsError { message: m.into(), pos: self.peek().pos }
    }
    fn enter(&mut self) -> Result<(), JsError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.err("code nested too deeply"));
        }
        Ok(())
    }
    /// Automatic semicolon insertion: `;`, or before `}` / end of input / a new line.
    fn semi(&mut self) -> Result<(), JsError> {
        if self.eat(";") || self.is("}") || self.at_eof() || self.peek().nl {
            return Ok(());
        }
        Err(self.err("expected ';'"))
    }
    fn with_in<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let saved = std::mem::replace(&mut self.no_in, false);
        let r = f(self);
        self.no_in = saved;
        r
    }

    // ------------------------------------------------------------------ statements
    fn stmt(&mut self) -> Result<S, JsError> {
        self.enter()?;
        let r = self.stmt_inner();
        self.depth -= 1;
        r
    }

    fn stmt_inner(&mut self) -> Result<S, JsError> {
        if self.eat(";") {
            return Ok(S::Empty);
        }
        if self.is("{") {
            return Ok(S::Block(self.block()?));
        }
        let kw = match &self.peek().t {
            T::Ident(w) => w.clone(),
            _ => String::new(),
        };
        if !kw.is_empty() && matches!(self.peek_t(1), T::P(":")) && !is_reserved(&kw) {
            self.next();
            self.next();
            return Ok(S::Labeled(kw, Box::new(self.stmt()?)));
        }
        match kw.as_str() {
            "var" | "const" => {
                self.next();
                let k = if kw == "var" { Kind::Var } else { Kind::Const };
                let d = self.declarators()?;
                self.semi()?;
                Ok(S::Var(k, d))
            }
            "let" if matches!(self.peek_t(1), T::Ident(_) | T::P("[") | T::P("{")) => {
                self.next();
                let d = self.declarators()?;
                self.semi()?;
                Ok(S::Var(Kind::Let, d))
            }
            "if" => {
                self.next();
                self.expect("(")?;
                let t = self.with_in(|p| p.expr())?;
                self.expect(")")?;
                let c = self.stmt()?;
                let a = if self.eat_kw("else") { Some(Box::new(self.stmt()?)) } else { None };
                Ok(S::If(t, Box::new(c), a))
            }
            "for" => self.for_stmt(),
            "while" => {
                self.next();
                self.expect("(")?;
                let t = self.with_in(|p| p.expr())?;
                self.expect(")")?;
                Ok(S::While(t, Box::new(self.stmt()?)))
            }
            "do" => {
                self.next();
                let b = self.stmt()?;
                if !self.eat_kw("while") {
                    return Err(self.err("expected 'while'"));
                }
                self.expect("(")?;
                let t = self.with_in(|p| p.expr())?;
                self.expect(")")?;
                self.eat(";");
                Ok(S::DoWhile(Box::new(b), t))
            }
            "return" => {
                self.next();
                let e = if self.is(";") || self.is("}") || self.at_eof() || self.peek().nl { None } else { Some(self.expr()?) };
                self.semi()?;
                Ok(S::Return(e))
            }
            "break" | "continue" => {
                self.next();
                let label = match &self.peek().t {
                    T::Ident(l) if !self.peek().nl && !is_reserved(l) => {
                        let l = l.clone();
                        self.next();
                        Some(l)
                    }
                    _ => None,
                };
                self.semi()?;
                Ok(if kw == "break" { S::Break(label) } else { S::Continue(label) })
            }
            "throw" => {
                self.next();
                if self.peek().nl {
                    return Err(self.err("illegal newline after throw"));
                }
                let e = self.expr()?;
                self.semi()?;
                Ok(S::Throw(e))
            }
            "try" => {
                self.next();
                let block = self.block()?;
                let (mut param, mut handler, mut finalizer) = (None, None, None);
                if self.eat_kw("catch") {
                    if self.eat("(") {
                        param = Some(self.binding()?);
                        self.expect(")")?;
                    }
                    handler = Some(self.block()?);
                }
                if self.eat_kw("finally") {
                    finalizer = Some(self.block()?);
                }
                if handler.is_none() && finalizer.is_none() {
                    return Err(self.err("try without catch or finally"));
                }
                Ok(S::Try { block, param, handler, finalizer })
            }
            "function" => Ok(S::Func(self.function(false)?)),
            "async" if matches!(self.peek_t(1), T::Ident(w) if w == "function") && !self.tok_at(1).nl => {
                self.next();
                Ok(S::Func(self.function(true)?))
            }
            "class" => Err(self.err("classes are not supported")),
            "switch" => self.switch_stmt(),
            "import" | "export" => Err(self.err("modules (import/export) are not supported")),
            _ => {
                let e = self.expr()?;
                self.semi()?;
                Ok(S::Expr(e))
            }
        }
    }

    fn switch_stmt(&mut self) -> Result<S, JsError> {
        self.next();
        self.expect("(")?;
        let d = self.with_in(|p| p.expr())?;
        self.expect(")")?;
        self.expect("{")?;
        let mut cases = Vec::new();
        while !self.eat("}") {
            let test = if self.eat_kw("default") {
                None
            } else if self.eat_kw("case") {
                Some(self.with_in(|p| p.expr())?)
            } else {
                return Err(self.err("expected 'case' or 'default'"));
            };
            self.expect(":")?;
            let mut body = Vec::new();
            while !self.is_kw("case") && !self.is_kw("default") && !self.is("}") {
                if self.at_eof() {
                    return Err(self.err("unterminated switch"));
                }
                body.push(self.stmt()?);
            }
            cases.push((test, body));
        }
        Ok(S::Switch(d, cases))
    }

    fn block(&mut self) -> Result<Vec<S>, JsError> {
        self.expect("{")?;
        self.with_in(|p| {
            let mut out = Vec::new();
            while !p.eat("}") {
                if p.at_eof() {
                    return Err(p.err("expected '}'"));
                }
                out.push(p.stmt()?);
            }
            Ok(out)
        })
    }

    fn declarators(&mut self) -> Result<Vec<(Pat, Option<E>)>, JsError> {
        let mut out = Vec::new();
        loop {
            let pat = self.binding()?;
            let init = if self.eat("=") { Some(self.assign()?) } else { None };
            out.push((pat, init));
            if !self.eat(",") {
                break;
            }
        }
        Ok(out)
    }

    fn for_stmt(&mut self) -> Result<S, JsError> {
        self.next();
        if self.is_kw("await") {
            return Err(self.err("'for await' is not supported"));
        }
        self.expect("(")?;
        let mut init = None;
        if !self.is(";") {
            let kind = match &self.peek().t {
                T::Ident(w) if w == "var" => Some(Kind::Var),
                T::Ident(w) if w == "const" => Some(Kind::Const),
                T::Ident(w) if w == "let" && matches!(self.peek_t(1), T::Ident(_) | T::P("[") | T::P("{")) => Some(Kind::Let),
                _ => None,
            };
            if let Some(k) = kind {
                self.next();
                let pat = self.binding()?;
                if self.is_kw("of") || self.is_kw("in") {
                    return self.for_of_rest(Some(k), pat);
                }
                self.no_in = true;
                let first = if self.eat("=") { Some(self.assign()?) } else { None };
                let mut decls = vec![(pat, first)];
                while self.eat(",") {
                    let p = self.binding()?;
                    let v = if self.eat("=") { Some(self.assign()?) } else { None };
                    decls.push((p, v));
                }
                self.no_in = false;
                init = Some(ForInit::Var(k, decls));
            } else {
                self.no_in = true;
                let e = self.expr()?;
                self.no_in = false;
                if self.is_kw("of") || self.is_kw("in") {
                    let pat = to_pattern(e).map_err(|m| self.err(&m))?;
                    return self.for_of_rest(None, pat);
                }
                init = Some(ForInit::Expr(e));
            }
        }
        self.expect(";")?;
        let test = if self.is(";") { None } else { Some(self.with_in(|p| p.expr())?) };
        self.expect(";")?;
        let update = if self.is(")") { None } else { Some(self.with_in(|p| p.expr())?) };
        self.expect(")")?;
        let body = self.stmt()?;
        Ok(S::For { init, test, update, body: Box::new(body) })
    }

    fn for_of_rest(&mut self, kind: Option<Kind>, pat: Pat) -> Result<S, JsError> {
        let is_in = self.is_kw("in");
        self.next();
        let iter = self.with_in(|p| if is_in { p.expr() } else { p.assign() })?;
        self.expect(")")?;
        let body = self.stmt()?;
        Ok(S::ForOf { kind, pat, iter, body: Box::new(body), is_in })
    }

    /// Binding pattern: identifier, `{...}` or `[...]`.
    fn binding(&mut self) -> Result<Pat, JsError> {
        self.enter()?;
        let r = self.binding_inner();
        self.depth -= 1;
        r
    }

    fn binding_inner(&mut self) -> Result<Pat, JsError> {
        if self.eat("{") {
            let mut props = Vec::new();
            let mut rest = None;
            while !self.eat("}") {
                if self.eat("...") {
                    rest = Some(Box::new(self.binding()?));
                    self.eat(",");
                    continue;
                }
                let key = self.prop_key()?;
                let pat = if self.eat(":") {
                    self.binding()?
                } else {
                    match &key {
                        PropKey::Name(n) => Pat::Ident(n.clone()),
                        PropKey::Computed(_) => return Err(self.err("computed key needs a binding")),
                    }
                };
                let def = if self.eat("=") { Some(self.assign()?) } else { None };
                props.push((key, pat, def));
                if !self.eat(",") {
                    self.expect("}")?;
                    break;
                }
            }
            return Ok(Pat::Obj { props, rest });
        }
        if self.eat("[") {
            let mut items = Vec::new();
            let mut rest = None;
            while !self.eat("]") {
                if self.eat(",") {
                    items.push(None);
                    continue;
                }
                if self.eat("...") {
                    rest = Some(Box::new(self.binding()?));
                    self.expect("]")?;
                    break;
                }
                let p = self.binding()?;
                let def = if self.eat("=") { Some(self.assign()?) } else { None };
                items.push(Some((p, def)));
                if !self.eat(",") {
                    self.expect("]")?;
                    break;
                }
            }
            return Ok(Pat::Arr { items, rest });
        }
        let t = self.next();
        match t.t {
            T::Ident(n) if !is_reserved(&n) => Ok(Pat::Ident(n)),
            _ => Err(JsError { message: "expected a binding name".into(), pos: t.pos }),
        }
    }

    fn prop_key(&mut self) -> Result<PropKey, JsError> {
        let t = self.next();
        Ok(match t.t {
            T::Ident(n) | T::Str(n) => PropKey::Name(n),
            T::Num(v) => PropKey::Name(num_key(v)),
            T::P("[") => {
                let e = self.with_in(|p| p.assign())?;
                self.expect("]")?;
                PropKey::Computed(e)
            }
            _ => return Err(JsError { message: "expected property name".into(), pos: t.pos }),
        })
    }

    /// At `function`.
    fn function(&mut self, is_async: bool) -> Result<Rc<Func>, JsError> {
        self.next();
        let generator = self.eat("*");
        let name = match &self.peek().t {
            T::Ident(n) => {
                let n = n.clone();
                self.next();
                Some(n)
            }
            _ => None,
        };
        let params = self.params()?;
        let body = self.block()?;
        Ok(Rc::new(Func { name, params, body: Body::Block(body), arrow: false, is_async, generator }))
    }

    fn params(&mut self) -> Result<Vec<Param>, JsError> {
        self.expect("(")?;
        self.with_in(|p| {
            let mut out = Vec::new();
            while !p.eat(")") {
                let rest = p.eat("...");
                let pat = p.binding()?;
                let default = if !rest && p.eat("=") { Some(p.assign()?) } else { None };
                out.push(Param { pat, default, rest });
                if !p.eat(",") {
                    p.expect(")")?;
                    break;
                }
            }
            Ok(out)
        })
    }

    // ----------------------------------------------------------------- expressions
    fn expr(&mut self) -> Result<E, JsError> {
        let first = self.assign()?;
        if !self.is(",") {
            return Ok(first);
        }
        let mut xs = vec![first];
        while self.eat(",") {
            xs.push(self.assign()?);
        }
        Ok(E::Seq(xs))
    }

    fn assign(&mut self) -> Result<E, JsError> {
        self.enter()?;
        let r = self.assign_inner();
        self.depth -= 1;
        r
    }

    fn assign_inner(&mut self) -> Result<E, JsError> {
        if let Some(f) = self.try_arrow()? {
            return Ok(f);
        }
        let lhs = self.cond()?;
        let op = match &self.peek().t {
            T::P(p) if ASSIGN_OPS.contains(p) => *p,
            _ => return Ok(lhs),
        };
        let pos = self.peek().pos;
        self.next();
        let target = if op == "=" {
            to_pattern(lhs).map_err(|m| JsError { message: m, pos })?
        } else {
            match lhs {
                E::Ident(n) => Pat::Ident(n),
                e @ (E::Member(_, _, false) | E::Index(_, _, false)) => Pat::Expr(e),
                _ => return Err(JsError { message: "invalid assignment target".into(), pos }),
            }
        };
        let value = self.assign()?;
        Ok(E::Assign { op, target: Box::new(target), value: Box::new(value) })
    }

    fn try_arrow(&mut self) -> Result<Option<E>, JsError> {
        let mut j = 0;
        let mut is_async = false;
        if matches!(self.peek_t(0), T::Ident(w) if w == "async") && !self.tok_at(1).nl {
            if matches!(self.peek_t(1), T::Ident(w) if w == "function") {
                self.next();
                return Ok(Some(E::Func(self.function(true)?)));
            }
            if matches!(self.peek_t(1), T::Ident(_) | T::P("(")) {
                j = 1;
                is_async = true;
            }
        }
        let arrow_at = match self.peek_t(j) {
            T::Ident(n) if !is_reserved(n) && matches!(self.peek_t(j + 1), T::P("=>")) => j + 1,
            T::P("(") => {
                let mut depth = 0i32;
                let mut k = j;
                loop {
                    match self.peek_t(k) {
                        T::P("(" | "[" | "{") => depth += 1,
                        T::P(")" | "]" | "}") => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        T::Eof => return Ok(None),
                        _ => {}
                    }
                    k += 1;
                }
                if matches!(self.peek_t(k + 1), T::P("=>")) {
                    k + 1
                } else {
                    return Ok(None);
                }
            }
            _ => return Ok(None),
        };
        if self.tok_at(arrow_at).nl {
            return Ok(None);
        }
        if is_async {
            self.next();
        }
        let params = if let T::Ident(n) = &self.peek().t {
            let n = n.clone();
            self.next();
            vec![Param { pat: Pat::Ident(n), default: None, rest: false }]
        } else {
            self.params()?
        };
        self.expect("=>")?;
        let body = if self.is("{") { Body::Block(self.block()?) } else { Body::Expr(self.assign()?) };
        Ok(Some(E::Func(Rc::new(Func { name: None, params, body, arrow: true, is_async, generator: false }))))
    }

    fn cond(&mut self) -> Result<E, JsError> {
        let test = self.binary(0)?;
        if self.eat("?") {
            let c = self.with_in(|p| p.assign())?;
            self.expect(":")?;
            let a = self.assign()?;
            return Ok(E::Cond(Box::new(test), Box::new(c), Box::new(a)));
        }
        Ok(test)
    }

    fn binary(&mut self, min: u8) -> Result<E, JsError> {
        Ok(self.binary_top(min)?.0)
    }

    fn binary_top(&mut self, min: u8) -> Result<(E, Option<&'static str>), JsError> {
        let mut l = self.unary()?;
        let mut top: Option<&'static str> = None;
        loop {
            let op: &'static str = match &self.peek().t {
                T::P(p) => p,
                T::Ident(w) if w == "instanceof" => "instanceof",
                T::Ident(w) if w == "in" && !self.no_in => "in",
                _ => break,
            };
            let Some((prec, right)) = infix(op) else { break };
            if prec < min {
                break;
            }
            self.next();
            let (r, r_top) = self.binary_top(if right { prec } else { prec + 1 })?;
            let logical = |o: Option<&str>| matches!(o, Some("||" | "&&"));
            if op == "??" && (logical(top) || logical(r_top)) || (op == "||" || op == "&&") && r_top == Some("??") {
                return Err(self.err("cannot mix '??' with '||' or '&&' without parentheses"));
            }
            l = E::Binary(op, Box::new(l), Box::new(r));
            top = Some(op);
        }
        Ok((l, top))
    }

    fn unary(&mut self) -> Result<E, JsError> {
        self.enter()?;
        let r = self.unary_inner();
        self.depth -= 1;
        r
    }

    fn unary_inner(&mut self) -> Result<E, JsError> {
        let op: Option<&'static str> = match &self.peek().t {
            T::P("!") => Some("!"),
            T::P("-") => Some("-"),
            T::P("+") => Some("+"),
            T::P("~") => Some("~"),
            T::Ident(w) if w == "typeof" => Some("typeof"),
            T::Ident(w) if w == "void" => Some("void"),
            T::Ident(w) if w == "delete" => Some("delete"),
            _ => None,
        };
        if let Some(op) = op {
            self.next();
            let e = self.unary()?;
            if self.is("**") {
                return Err(self.err("unary operator before '**' needs parentheses"));
            }
            return Ok(E::Unary(op, Box::new(e)));
        }
        if self.is_kw("await") {
            self.next();
            return Ok(E::Await(Box::new(self.unary()?)));
        }
        if self.is("++") || self.is("--") {
            let op = if self.is("++") { "++" } else { "--" };
            self.next();
            let t = self.unary()?;
            check_update_target(&t).map_err(|m| self.err(&m))?;
            return Ok(E::Update { op, prefix: true, target: Box::new(t) });
        }
        let e = self.postfix()?;
        if (self.is("++") || self.is("--")) && !self.peek().nl {
            let op = if self.is("++") { "++" } else { "--" };
            check_update_target(&e).map_err(|m| self.err(&m))?;
            self.next();
            return Ok(E::Update { op, prefix: false, target: Box::new(e) });
        }
        Ok(e)
    }

    fn args(&mut self) -> Result<Vec<E>, JsError> {
        self.with_in(|p| {
            let mut a = Vec::new();
            while !p.is(")") {
                if p.eat("...") {
                    a.push(E::Spread(Box::new(p.assign()?)));
                } else {
                    a.push(p.assign()?);
                }
                if !p.eat(",") {
                    break;
                }
            }
            p.expect(")")?;
            Ok(a)
        })
    }

    fn member_name(&mut self) -> Result<String, JsError> {
        let t = self.next();
        match t.t {
            T::Ident(n) => Ok(n),
            T::P("#") => Err(JsError { message: "private fields are not supported".into(), pos: t.pos }),
            _ => Err(JsError { message: "expected property name".into(), pos: t.pos }),
        }
    }

    fn postfix(&mut self) -> Result<E, JsError> {
        let mut e = if self.is_kw("new") { self.new_expr()? } else { self.primary()? };
        loop {
            if self.eat(".") {
                e = E::Member(Box::new(e), self.member_name()?, false);
            } else if self.eat("?.") {
                if self.eat("[") {
                    let ix = self.with_in(|p| p.expr())?;
                    self.expect("]")?;
                    e = E::Index(Box::new(e), Box::new(ix), true);
                } else if self.eat("(") {
                    e = E::Call(Box::new(e), self.args()?, true);
                } else {
                    e = E::Member(Box::new(e), self.member_name()?, true);
                }
            } else if self.eat("[") {
                let ix = self.with_in(|p| p.expr())?;
                self.expect("]")?;
                e = E::Index(Box::new(e), Box::new(ix), false);
            } else if self.eat("(") {
                e = E::Call(Box::new(e), self.args()?, false);
            } else if matches!(self.peek().t, T::Tpl(_)) && !self.peek().nl {
                self.next();
                e = E::TaggedTpl;
            } else {
                return Ok(e);
            }
        }
    }

    fn new_expr(&mut self) -> Result<E, JsError> {
        self.next(); // `new`
        self.enter()?;
        let callee = if self.is_kw("new") { self.new_expr() } else { self.primary() };
        self.depth -= 1;
        let mut callee = callee?;
        loop {
            if self.eat(".") {
                callee = E::Member(Box::new(callee), self.member_name()?, false);
            } else if self.eat("[") {
                let ix = self.with_in(|p| p.expr())?;
                self.expect("]")?;
                callee = E::Index(Box::new(callee), Box::new(ix), false);
            } else {
                break;
            }
        }
        let args = if self.eat("(") { self.args()? } else { vec![] };
        Ok(E::New(Box::new(callee), args))
    }

    fn primary(&mut self) -> Result<E, JsError> {
        let t = self.next();
        Ok(match t.t {
            T::Num(v) => E::Num(v),
            T::Str(v) => E::Str(v),
            T::Regex { pattern, flags } => E::Regex { pattern, flags },
            T::Tpl(chunks) => {
                let mut parts = Vec::new();
                for c in chunks {
                    parts.push(match c {
                        TplChunk::Str(v) => TplPart::Str(v),
                        TplChunk::Code(src) => {
                            let e = parse_expression(&src, self.depth + 4).map_err(|e| JsError { message: e.message, pos: t.pos })?;
                            TplPart::Expr(e)
                        }
                    });
                }
                E::Tpl(parts)
            }
            T::Ident(n) => match n.as_str() {
                "true" => E::Bool(true),
                "false" => E::Bool(false),
                "null" => E::Null,
                "undefined" => E::Undef,
                "this" => E::This,
                "function" => {
                    self.i -= 1;
                    E::Func(self.function(false)?)
                }
                "class" => E::Class,
                "super" | "import" | "yield" => return Err(JsError { message: format!("'{n}' is not supported"), pos: t.pos }),
                w if is_reserved(w) => return Err(JsError { message: format!("unexpected keyword '{w}'"), pos: t.pos }),
                _ => E::Ident(n),
            },
            T::P("(") => {
                let e = self.with_in(|p| p.expr())?;
                self.expect(")")?;
                e
            }
            T::P("[") => self.with_in(|p| p.array_lit())?,
            T::P("{") => self.with_in(|p| p.object_lit())?,
            T::P("#") => return Err(JsError { message: "private fields are not supported".into(), pos: t.pos }),
            _ => return Err(JsError { message: "unexpected token".into(), pos: t.pos }),
        })
    }

    /// After `[`.
    fn array_lit(&mut self) -> Result<E, JsError> {
        let mut items = Vec::new();
        while !self.is("]") {
            if self.eat(",") {
                items.push(E::Undef);
                continue;
            }
            if self.eat("...") {
                items.push(E::Spread(Box::new(self.assign()?)));
            } else {
                items.push(self.assign()?);
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect("]")?;
        Ok(E::Array(items))
    }

    /// After `{`.
    fn object_lit(&mut self) -> Result<E, JsError> {
        let mut props = Vec::new();
        while !self.is("}") {
            if self.eat("...") {
                props.push(Prop::Spread(self.assign()?));
            } else {
                let plain_next = |p: &Self| matches!(p.peek_t(1), T::P(":" | "," | "(" | "}" | "="));
                let is_async = self.is_kw("async") && !plain_next(self) && !self.tok_at(1).nl;
                let accessor = (self.is_kw("get") || self.is_kw("set")) && !plain_next(self);
                if is_async {
                    self.next();
                }
                if accessor {
                    self.next();
                    let _ = self.prop_key()?;
                    let _ = self.params()?;
                    let _ = self.block()?;
                    props.push(Prop::Accessor);
                } else {
                    let key = self.prop_key()?;
                    if self.is("(") {
                        let params = self.params()?;
                        let body = self.block()?;
                        let name = if let PropKey::Name(n) = &key { Some(n.clone()) } else { None };
                        let f = Func { name, params, body: Body::Block(body), arrow: false, is_async, generator: false };
                        props.push(Prop::KV(key, E::Func(Rc::new(f))));
                    } else if self.eat(":") {
                        props.push(Prop::KV(key, self.assign()?));
                    } else {
                        let PropKey::Name(n) = key else { return Err(self.err("expected ':'")) };
                        if self.eat("=") {
                            let d = self.assign()?;
                            props.push(Prop::KV(PropKey::Name(n.clone()), E::CoverInit(n, Box::new(d))));
                        } else {
                            props.push(Prop::KV(PropKey::Name(n.clone()), E::Ident(n)));
                        }
                    }
                }
            }
            if !self.eat(",") {
                break;
            }
        }
        self.expect("}")?;
        Ok(E::Object(props))
    }
}

fn check_update_target(e: &E) -> Result<(), String> {
    match e {
        E::Ident(_) | E::Member(_, _, false) | E::Index(_, _, false) => Ok(()),
        _ => Err("invalid increment/decrement target".into()),
    }
}

/// Convert an expression on the left of `=` (or a `for-of` head) into an assignment pattern.
pub fn to_pattern(e: E) -> Result<Pat, String> {
    Ok(match e {
        E::Ident(n) => Pat::Ident(n),
        m @ (E::Member(_, _, false) | E::Index(_, _, false)) => Pat::Expr(m),
        E::Array(items) => {
            let mut out = Vec::new();
            let mut rest = None;
            let n = items.len();
            for (k, it) in items.into_iter().enumerate() {
                match it {
                    E::Spread(x) if k + 1 == n => rest = Some(Box::new(to_pattern(*x)?)),
                    E::Undef => out.push(None),
                    E::Assign { op: "=", target, value } => out.push(Some((*target, Some(*value)))),
                    x => out.push(Some((to_pattern(x)?, None))),
                }
            }
            Pat::Arr { items: out, rest }
        }
        E::Object(props) => {
            let mut out = Vec::new();
            let mut rest = None;
            for p in props {
                match p {
                    Prop::Spread(x) => rest = Some(Box::new(to_pattern(x)?)),
                    Prop::KV(k, E::CoverInit(n, d)) => out.push((k, Pat::Ident(n), Some(*d))),
                    Prop::KV(k, E::Assign { op: "=", target, value }) => out.push((k, *target, Some(*value))),
                    Prop::KV(k, v) => out.push((k, to_pattern(v)?, None)),
                    Prop::Accessor => return Err("invalid destructuring target".into()),
                }
            }
            Pat::Obj { props: out, rest }
        }
        _ => return Err("invalid assignment target".into()),
    })
}

fn num_key(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        v.to_string()
    }
}

pub fn is_reserved(w: &str) -> bool {
    matches!(
        w,
        "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "export"
            | "extends"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "new"
            | "return"
            | "super"
            | "switch"
            | "throw"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "true"
            | "false"
            | "null"
    )
}

/// 1-based line and column of a byte offset, for error messages.
pub fn line_col(src: &str, pos: usize) -> (usize, usize) {
    let mut p = pos.min(src.len());
    while !src.is_char_boundary(p) {
        p -= 1;
    }
    let before = &src[..p];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> Vec<S> {
        parse_program(src).unwrap_or_else(|e| panic!("{src}: {e:?}"))
    }

    #[test]
    fn asi_and_declarations() {
        let p = ok("const a = 1\nlet b = a\nb++\nreturn\na");
        assert_eq!(p.len(), 5);
        assert!(matches!(p[3], S::Return(None)));
    }

    #[test]
    fn arrows_and_functions() {
        let p = ok("const f = async ({a, b = 2}, ...rest) => { return a }\nconst g = x => x * 2\nfunction h(n) { return n }");
        assert!(matches!(&p[0], S::Var(Kind::Const, d) if matches!(&d[0].1, Some(E::Func(f)) if f.is_async && f.params.len() == 2)));
        assert!(matches!(&p[2], S::Func(f) if f.name.as_deref() == Some("h")));
    }

    #[test]
    fn loops() {
        let p = ok("for (const [k, v] of Object.entries(o)) {}\nfor (let i = 0, n = a.length; i < n; i++) continue\nfor (k in o);");
        assert!(matches!(&p[0], S::ForOf { is_in: false, pat: Pat::Arr { .. }, .. }));
        assert!(matches!(&p[1], S::For { init: Some(ForInit::Var(Kind::Let, d)), .. } if d.len() == 2));
        assert!(matches!(&p[2], S::ForOf { is_in: true, kind: None, .. }));
    }

    #[test]
    fn destructuring_assignment_and_objects() {
        let p = ok("[a, b] = [b, a];\n({x, y = 1} = o);\nconst o2 = {m(a) { return a }, [k]: 1, ...r, 'q': 2}");
        assert!(matches!(&p[0], S::Expr(E::Assign { target, .. }) if matches!(**target, Pat::Arr { .. })));
        assert!(matches!(&p[1], S::Expr(E::Assign { target, .. }) if matches!(&**target, Pat::Obj { props, .. } if props[1].2.is_some())));
    }

    #[test]
    fn control_flow_statements() {
        ok("try { x() } catch { } finally { y() }");
        ok("try { x() } catch (e) { throw new Error(e.message) }");
        ok("switch (a) { case 1: b(); break; default: c() }");
        ok("do { i++ } while (i < 3)");
        ok("outer: for (;;) { break outer }");
        ok("if (a) b(); else if (c) d(); else { e() }");
    }

    #[test]
    fn regex_in_calls_and_precedence() {
        let p = ok("const s = t.replace(/<[^>]*>/g, '').trim();\nconst z = a ?? (b || c);\nconst q = 'a' in o && !(x instanceof Y)");
        assert_eq!(p.len(), 3);
        assert!(parse_program("a ?? b || c").is_err());
        assert!(parse_program("-2 ** 2").is_err());
    }

    #[test]
    fn errors_are_reported() {
        assert!(parse_program("class A {}").is_err());
        assert!(parse_program("import x from 'y'").is_err());
        assert!(parse_program("let x = ;").is_err());
        let deep = "(".repeat(5000) + "1" + &")".repeat(5000);
        let r = std::thread::Builder::new().stack_size(8 << 20).spawn(move || parse_program(&deep).is_err()).unwrap().join().unwrap();
        assert!(r);
    }
}
