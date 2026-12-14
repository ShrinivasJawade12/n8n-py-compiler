//! Translates the target-independent expression AST into Python that calls the runtime's
//! JavaScript-semantics helpers (`J` = runtime.jsvalues, `O` = runtime.jsobjects).
//! Anything outside the supported subset is an error: the caller reports it, never guesses.

use super::py::{self, attr, call, mcall, name, Py};
use crate::frontend::expr_parser::{Expr, TplPart};
use std::collections::BTreeSet;

/// n8n variables and the attribute of the runtime `ExprContext` (`c`) they map to.
pub const DOLLAR: &[(&str, &str)] = &[
    ("$json", "json"),
    ("$binary", "binary"),
    ("$input", "input"),
    ("$node", "node_map"),
    ("$now", "now"),
    ("$today", "today"),
    ("$env", "env"),
    ("$vars", "vars"),
    ("$execution", "execution"),
    ("$workflow", "workflow"),
    ("$runIndex", "run_index"),
    ("$itemIndex", "item_index"),
    ("$prevNode", "prev_node"),
    ("$parameter", "parameter"),
];

/// JavaScript globals provided by `runtime.jsobjects.GLOBALS`.
pub const GLOBALS: &[&str] = &[
    "Math",
    "JSON",
    "Object",
    "Array",
    "String",
    "Number",
    "Boolean",
    "parseInt",
    "parseFloat",
    "isNaN",
    "encodeURIComponent",
    "decodeURIComponent",
    "DateTime",
    "Date",
    "NaN",
    "Infinity",
];

#[derive(Default)]
pub struct ExprTranslator {
    /// Arrow-function parameters in scope (JS name).
    scopes: Vec<BTreeSet<String>>,
    /// Extra JS names bound by an enclosing construct (e.g. Code-node locals), JS name → Python.
    pub bound: Vec<(String, String)>,
    tmp: usize,
}

pub type TResult = Result<Py, String>;

enum Link {
    Member(String),
    Index(Py),
    Call(Vec<Py>),
}

impl ExprTranslator {
    pub fn new() -> Self {
        Self::default()
    }

    fn fresh(&mut self) -> String {
        self.tmp += 1;
        format!("_t{}", self.tmp)
    }

    fn local(&self, n: &str) -> Option<String> {
        if self.scopes.iter().rev().any(|s| s.contains(n)) {
            return Some(format!("v_{}", py_ident(n)));
        }
        self.bound.iter().rev().find(|(js, _)| js == n).map(|(_, p)| p.clone())
    }

    pub fn expr(&mut self, e: &Expr) -> TResult {
        Ok(match e {
            Expr::Num { v } => py::num(*v),
            Expr::Str { v } => py::s(v),
            Expr::Bool { v } => Py::Bool(*v),
            Expr::Null => Py::None,
            Expr::Undefined => name("J.U"),
            Expr::Ident { name: n } => self.ident(n)?,
            Expr::Template { parts } => {
                let mut ps = vec![];
                for p in parts {
                    ps.push(match p {
                        TplPart::Str { v } => py::s(v),
                        TplPart::Expr { e } => self.expr(e)?,
                    });
                }
                mcall("J", "tpl", vec![Py::List(ps)])
            }
            Expr::Array { items } => {
                let mut xs = vec![];
                for x in items {
                    xs.push(self.expr(x)?);
                }
                mcall("J", "arr", vec![Py::List(xs)])
            }
            Expr::Object { props } => {
                let mut pairs = vec![];
                for (k, v) in props {
                    if let Expr::Spread { expr } = v {
                        pairs.push(Py::Tuple(vec![mcall("J", "Spread", vec![self.expr(expr)?]), Py::None]));
                    } else {
                        pairs.push(Py::Tuple(vec![py::s(k), self.expr(v)?]));
                    }
                }
                mcall("J", "obj", vec![Py::List(pairs)])
            }
            Expr::Spread { expr } => mcall("J", "Spread", vec![self.expr(expr)?]),
            Expr::Member { .. } | Expr::Index { .. } | Expr::Call { .. } => self.chain(e)?,
            Expr::New { callee, args } => {
                let Expr::Ident { name: n } = callee.as_ref() else {
                    return Err("'new' with a computed constructor".into());
                };
                if n != "Date" {
                    return Err(format!("'new {n}()' is not supported"));
                }
                mcall("O", "new", vec![py::s(n), Py::List(self.args(args)?)])
            }
            Expr::Unary { op, expr } => self.unary(op, expr)?,
            Expr::Binary { op, l, r } => self.binary(op, l, r)?,
            Expr::Cond { test, cons, alt } => Py::IfExp {
                test: Box::new(mcall("J", "truthy", vec![self.expr(test)?])),
                body: Box::new(self.expr(cons)?),
                orelse: Box::new(self.expr(alt)?),
            },
            Expr::Arrow { params, body } => {
                self.scopes.push(params.iter().cloned().collect());
                let b = self.expr(body);
                self.scopes.pop();
                Py::Lambda {
                    params: params.iter().map(|p| (format!("v_{}", py_ident(p)), Some(name("J.U")))).collect(),
                    rest: true,
                    body: Box::new(b?),
                }
            }
            Expr::Opaque { src } => return Err(format!("unsupported JavaScript: {}", truncate(src))),
        })
    }

    fn args(&mut self, args: &[Expr]) -> Result<Vec<Py>, String> {
        args.iter().map(|a| self.expr(a)).collect()
    }

    fn ident(&mut self, n: &str) -> TResult {
        if let Some(l) = self.local(n) {
            return Ok(name(&l));
        }
        if let Some((_, a)) = DOLLAR.iter().find(|(d, _)| *d == n) {
            return Ok(attr(name("c"), a));
        }
        if n == "undefined" {
            return Ok(name("J.U"));
        }
        if GLOBALS.contains(&n) {
            return Ok(Py::Index(Box::new(name("O.GLOBALS")), Box::new(py::s(n))));
        }
        if n.starts_with('$') {
            return Err(format!("n8n variable '{n}' is not supported"));
        }
        if n == "this" || n == "arguments" {
            return Err(format!("'{n}' is not supported"));
        }
        // An unknown free identifier is a ReferenceError in n8n too.
        Ok(mcall("J", "ref_error", vec![py::s(n)]))
    }

    /// Member/index/call chains, with JS optional-chaining short-circuit semantics:
    /// `a?.b.c` is `undefined` when `a` is nullish, without evaluating `.b.c`.
    fn chain(&mut self, e: &Expr) -> TResult {
        let mut links: Vec<(Link, bool)> = vec![];
        let mut cur = e;
        loop {
            match cur {
                Expr::Member { obj, prop, optional } => {
                    links.push((Link::Member(prop.clone()), *optional));
                    cur = obj;
                }
                Expr::Index { obj, index, optional } => {
                    let i = self.expr(index)?;
                    links.push((Link::Index(i), *optional));
                    cur = obj;
                }
                Expr::Call { callee, args, optional } => {
                    let a = self.args(args)?;
                    links.push((Link::Call(a), *optional));
                    cur = callee;
                }
                _ => break,
            }
        }
        links.reverse();
        let mut i = 0;
        // Special bases: `$('Node')`, `$items(...)`.
        let mut val = match (cur, links.first()) {
            (Expr::Ident { name: n }, Some((Link::Call(args), false))) if n == "$" && self.local("$").is_none() => {
                if args.len() != 1 {
                    return Err("$() takes exactly one node name".into());
                }
                i = 1;
                call(attr(name("c"), "dollar"), vec![args[0].clone()])
            }
            (Expr::Ident { name: n }, Some((Link::Call(args), false))) if n == "$items" && self.local("$items").is_none() => {
                i = 1;
                call(attr(name("c"), "items_fn"), args.clone())
            }
            _ => self.expr(cur)?,
        };
        let mut guards: Vec<(String, Py)> = vec![];
        while i < links.len() {
            let (link, optional) = &links[i];
            if *optional {
                let t = self.fresh();
                guards.push((t.clone(), val));
                val = name(&t);
            }
            match link {
                Link::Member(p) => {
                    // A method call: `obj.m(args)` / `obj?.m(args)`.
                    if let Some((Link::Call(args), call_opt)) = links.get(i + 1) {
                        if *call_opt {
                            return Err("optional call 'obj.m?.()' is not supported".into());
                        }
                        val = mcall("O", "call", vec![val, py::s(p), Py::List(args.clone())]);
                        i += 2;
                        continue;
                    }
                    val = mcall("O", "get", vec![val, py::s(p)]);
                }
                Link::Index(ix) => {
                    if let Some((Link::Call(_), _)) = links.get(i + 1) {
                        return Err("computed method calls 'obj[x]()' are not supported".into());
                    }
                    val = mcall("O", "get", vec![val, ix.clone()]);
                }
                Link::Call(args) => {
                    val = mcall("O", "invoke", vec![val, Py::List(args.clone())]);
                }
            }
            i += 1;
        }
        for (t, g) in guards.into_iter().rev() {
            val = Py::IfExp {
                test: Box::new(mcall("J", "nullish_p", vec![Py::Walrus(t, Box::new(g))])),
                body: Box::new(name("J.U")),
                orelse: Box::new(val),
            };
        }
        Ok(val)
    }

    fn unary(&mut self, op: &str, x: &Expr) -> TResult {
        Ok(match op {
            "!" => Py::Not(Box::new(mcall("J", "truthy", vec![self.expr(x)?]))),
            "-" => mcall("J", "neg", vec![self.expr(x)?]),
            "+" => mcall("J", "to_num", vec![self.expr(x)?]),
            "typeof" => {
                // `typeof undeclared` is "undefined", not a ReferenceError.
                if let Expr::Ident { name: n } = x {
                    if self.local(n).is_none() && !n.starts_with('$') && !GLOBALS.contains(&n.as_str()) {
                        return Ok(py::s("undefined"));
                    }
                }
                mcall("J", "typeof", vec![self.expr(x)?])
            }
            "void" => mcall("J", "void", vec![self.expr(x)?]),
            other => return Err(format!("unary operator '{other}' is not supported")),
        })
    }

    fn binary(&mut self, op: &str, l: &Expr, r: &Expr) -> TResult {
        let lazy = |t: &mut Self, r: &Expr| -> TResult { Ok(Py::Lambda { params: vec![], rest: false, body: Box::new(t.expr(r)?) }) };
        let f = match op {
            "&&" => return Ok(mcall("J", "and_", vec![self.expr(l)?, lazy(self, r)?])),
            "||" => return Ok(mcall("J", "or_", vec![self.expr(l)?, lazy(self, r)?])),
            "??" => return Ok(mcall("J", "nullish", vec![self.expr(l)?, lazy(self, r)?])),
            "!==" => return Ok(Py::Not(Box::new(mcall("J", "strict_eq", vec![self.expr(l)?, self.expr(r)?])))),
            "!=" => return Ok(Py::Not(Box::new(mcall("J", "loose_eq", vec![self.expr(l)?, self.expr(r)?])))),
            "+" => "add",
            "-" => "sub",
            "*" => "mul",
            "/" => "div",
            "%" => "mod",
            "**" => "pow_",
            "===" => "strict_eq",
            "==" => "loose_eq",
            "<" => "lt",
            ">" => "gt",
            "<=" => "le",
            ">=" => "ge",
            other => return Err(format!("operator '{other}' is not supported")),
        };
        Ok(mcall("J", f, vec![self.expr(l)?, self.expr(r)?]))
    }
}

/// JS identifier → valid Python identifier (`$` and non-ASCII are escaped).
pub fn py_ident(n: &str) -> String {
    let mut o = String::new();
    for c in n.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            o.push(c);
        } else {
            o.push_str(&format!("_u{:x}_", c as u32));
        }
    }
    o
}

fn truncate(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    if t.len() < s.len() {
        format!("{t}…")
    } else {
        t
    }
}

/// `lambda c: <expr>` for a whole expression.
pub fn lambda_c(body: Py) -> Py {
    Py::Lambda { params: vec![("c".into(), None)], rest: false, body: Box::new(body) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::expr_parser::parse_expr;

    fn t(src: &str) -> String {
        ExprTranslator::new().expr(&parse_expr(src).unwrap()).unwrap().render()
    }

    #[test]
    fn basics() {
        assert_eq!(t("$json.a + 1"), "J.add(O.get(c.json, \"a\"), 1)");
        assert_eq!(t("$('Make Items').all().length"), "O.get(O.call(c.dollar(\"Make Items\"), \"all\", []), \"length\")");
        assert_eq!(t("a ? 1 : 2"), "(1 if J.truthy(J.ref_error(\"a\")) else 2)");
        assert_eq!(t("[1,2].map(n => n * 2)"), "O.call(J.arr([1, 2]), \"map\", [(lambda v_n=J.U, *_: J.mul(v_n, 2))])");
        assert_eq!(t("typeof foo"), "\"undefined\"");
        assert_eq!(t("Math.max(1, 2)"), "O.call(O.GLOBALS[\"Math\"], \"max\", [1, 2])");
    }

    #[test]
    fn optional_chain_short_circuits_whole_chain() {
        assert_eq!(t("$json.a?.b.c"), "(J.U if J.nullish_p((_t1 := O.get(c.json, \"a\"))) else O.get(O.get(_t1, \"b\"), \"c\"))");
    }

    #[test]
    fn unsupported_is_an_error() {
        let mut tr = ExprTranslator::new();
        assert!(tr.expr(&parse_expr("a in b").unwrap()).is_err());
        assert!(tr.expr(&parse_expr("$fromAI('x')").unwrap()).is_err());
        assert!(tr.expr(&parse_expr("new Foo()").unwrap()).is_err());
    }
}
