//! A small Python syntax tree and printer. Code generation builds these nodes instead of
//! concatenating source text, so every emitted construct is well-formed by construction.
//! Compound expressions are always parenthesised when nested, which keeps the printer simple
//! and precedence-safe.

use std::fmt::Write;

#[derive(Debug, Clone, PartialEq)]
pub enum Py {
    Name(String),
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    None,
    Attr(Box<Py>, String),
    Index(Box<Py>, Box<Py>),
    Call(Box<Py>, Vec<Py>, Vec<(String, Py)>),
    List(Vec<Py>),
    Tuple(Vec<Py>),
    Dict(Vec<(Py, Py)>),
    /// `lambda a=DEFAULT, *_: body` — `defaults` gives each parameter's default (or none).
    Lambda {
        params: Vec<(String, Option<Py>)>,
        rest: bool,
        body: Box<Py>,
    },
    IfExp {
        test: Box<Py>,
        body: Box<Py>,
        orelse: Box<Py>,
    },
    Not(Box<Py>),
    Walrus(String, Box<Py>),
    Await(Box<Py>),
}

pub fn name(s: &str) -> Py {
    Py::Name(s.into())
}
pub fn s(v: &str) -> Py {
    Py::Str(v.into())
}
pub fn attr(o: Py, a: &str) -> Py {
    Py::Attr(Box::new(o), a.into())
}
/// `module.func(args...)`
pub fn call(f: Py, args: Vec<Py>) -> Py {
    Py::Call(Box::new(f), args, vec![])
}
pub fn mcall(module: &str, func: &str, args: Vec<Py>) -> Py {
    call(attr(name(module), func), args)
}

/// A Python number literal for a JS number (integral values print without `.0`).
pub fn num(v: f64) -> Py {
    if v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
        Py::Int(v as i64)
    } else {
        Py::Float(v)
    }
}

/// Python string literal (double quotes, escapes for control characters).
pub fn str_lit(v: &str) -> String {
    let mut o = String::with_capacity(v.len() + 2);
    o.push('"');
    for c in v.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(o, "\\x{:02x}", c as u32);
            }
            '\u{2028}' | '\u{2029}' | '\u{feff}' => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn float_lit(v: f64) -> String {
    if v.is_nan() {
        return "float(\"nan\")".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "float(\"inf\")".into() } else { "float(\"-inf\")".into() };
    }
    let r = format!("{v:?}");
    if r.contains(['.', 'e', 'E']) {
        r
    } else {
        format!("{r}.0")
    }
}

impl Py {
    /// Render on one line.
    pub fn render(&self) -> String {
        let mut o = String::new();
        self.write(&mut o);
        o
    }

    fn write(&self, o: &mut String) {
        match self {
            Py::Name(n) => o.push_str(n),
            Py::Str(v) => o.push_str(&str_lit(v)),
            Py::Int(i) => {
                let _ = write!(o, "{i}");
            }
            Py::Float(f) => o.push_str(&float_lit(*f)),
            Py::Bool(b) => o.push_str(if *b { "True" } else { "False" }),
            Py::None => o.push_str("None"),
            Py::Attr(x, a) => {
                x.write_operand(o);
                o.push('.');
                o.push_str(a);
            }
            Py::Index(x, i) => {
                x.write_operand(o);
                o.push('[');
                i.write(o);
                o.push(']');
            }
            Py::Call(f, args, kw) => {
                f.write_operand(o);
                o.push('(');
                let mut first = true;
                for a in args {
                    if !first {
                        o.push_str(", ");
                    }
                    first = false;
                    a.write(o);
                }
                for (k, v) in kw {
                    if !first {
                        o.push_str(", ");
                    }
                    first = false;
                    o.push_str(k);
                    o.push('=');
                    v.write(o);
                }
                o.push(')');
            }
            Py::List(xs) => seq(o, "[", "]", xs, false),
            Py::Tuple(xs) => seq(o, "(", ")", xs, xs.len() == 1),
            Py::Dict(kv) => {
                o.push('{');
                for (i, (k, v)) in kv.iter().enumerate() {
                    if i > 0 {
                        o.push_str(", ");
                    }
                    k.write(o);
                    o.push_str(": ");
                    v.write(o);
                }
                o.push('}');
            }
            Py::Lambda { params, rest, body } => {
                o.push_str("(lambda");
                let mut parts: Vec<String> = params
                    .iter()
                    .map(|(n, d)| match d {
                        Some(d) => format!("{n}={}", d.render()),
                        None => n.clone(),
                    })
                    .collect();
                if *rest {
                    parts.push("*_".into());
                }
                if !parts.is_empty() {
                    o.push(' ');
                    o.push_str(&parts.join(", "));
                }
                o.push_str(": ");
                body.write(o);
                o.push(')');
            }
            Py::IfExp { test, body, orelse } => {
                o.push('(');
                body.write(o);
                o.push_str(" if ");
                test.write(o);
                o.push_str(" else ");
                orelse.write(o);
                o.push(')');
            }
            Py::Not(x) => {
                o.push_str("(not ");
                x.write(o);
                o.push(')');
            }
            Py::Walrus(n, x) => {
                let _ = write!(o, "({n} := ");
                x.write(o);
                o.push(')');
            }
            Py::Await(x) => {
                o.push_str("(await ");
                x.write(o);
                o.push(')');
            }
        }
    }

    /// Operands of `.attr`, `[i]` and calls: atoms print as-is; numbers need parentheses
    /// (`(1).x`), everything else already prints with its own brackets.
    fn write_operand(&self, o: &mut String) {
        match self {
            Py::Int(_) | Py::Float(_) => {
                o.push('(');
                self.write(o);
                o.push(')');
            }
            _ => self.write(o),
        }
    }

    /// Render, breaking long dicts/lists/calls over several lines (for readable parameter tables).
    pub fn pretty(&self, indent: usize) -> String {
        let flat = self.render();
        if flat.len() + indent <= 100 {
            return flat;
        }
        let pad = " ".repeat(indent + 4);
        let close = " ".repeat(indent);
        match self {
            Py::Dict(kv) if !kv.is_empty() => {
                let body: Vec<String> = kv.iter().map(|(k, v)| format!("{pad}{}: {},", k.render(), v.pretty(indent + 4))).collect();
                format!("{{\n{}\n{close}}}", body.join("\n"))
            }
            Py::List(xs) if !xs.is_empty() => {
                let body: Vec<String> = xs.iter().map(|x| format!("{pad}{},", x.pretty(indent + 4))).collect();
                format!("[\n{}\n{close}]", body.join("\n"))
            }
            Py::Call(f, args, kw) if !args.is_empty() || !kw.is_empty() => {
                let mut body: Vec<String> = args.iter().map(|x| format!("{pad}{},", x.pretty(indent + 4))).collect();
                body.extend(kw.iter().map(|(k, v)| format!("{pad}{k}={},", v.pretty(indent + 4))));
                let mut head = String::new();
                f.write_operand(&mut head);
                format!("{head}(\n{}\n{close})", body.join("\n"))
            }
            _ => flat,
        }
    }
}

fn seq(o: &mut String, open: &str, close: &str, xs: &[Py], trailing_comma: bool) {
    o.push_str(open);
    for (i, x) in xs.iter().enumerate() {
        if i > 0 {
            o.push_str(", ");
        }
        x.write(o);
    }
    if trailing_comma {
        o.push(',');
    }
    o.push_str(close);
}

/// Python statements used by the generator.
#[derive(Debug, Clone)]
pub enum Stmt {
    Docstring(String),
    FromImport(String, Vec<String>),
    Import(String),
    Assign(String, Py),
    AsyncDef {
        name: String,
        params: Vec<String>,
        body: Vec<Stmt>,
    },
    Def {
        name: String,
        params: Vec<String>,
        body: Vec<Stmt>,
    },
    Return(Py),
    Raise(Py),
    Expr(Py),
    Comment(String),
    Blank,
    If {
        test: Py,
        body: Vec<Stmt>,
        orelse: Vec<Stmt>,
    },
    While {
        test: Py,
        body: Vec<Stmt>,
    },
    For {
        target: String,
        iter: Py,
        body: Vec<Stmt>,
    },
    /// `try` with an optional `except Exception as <name>` handler and a `finally` body.
    Try {
        body: Vec<Stmt>,
        handler: Option<(String, Vec<Stmt>)>,
        finalbody: Vec<Stmt>,
    },
    Break,
    Continue,
    Nonlocal(Vec<String>),
}

/// Render a module.
pub fn module(stmts: &[Stmt]) -> String {
    let mut o = String::new();
    for st in stmts {
        write_stmt(&mut o, st, 0);
    }
    while o.ends_with("\n\n") {
        o.pop();
    }
    o
}

fn write_stmt(o: &mut String, st: &Stmt, ind: usize) {
    let pad = " ".repeat(ind);
    match st {
        Stmt::Docstring(d) => {
            let safe = d.replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
            let _ = writeln!(o, "{pad}\"\"\"{safe}\"\"\"");
        }
        Stmt::FromImport(m, names) => {
            let _ = writeln!(o, "{pad}from {m} import {}", names.join(", "));
        }
        Stmt::Import(m) => {
            let _ = writeln!(o, "{pad}import {m}");
        }
        Stmt::Assign(n, v) => {
            let _ = writeln!(o, "{pad}{n} = {}", v.pretty(ind));
        }
        Stmt::AsyncDef { name, params, body } | Stmt::Def { name, params, body } => {
            let kw = if matches!(st, Stmt::AsyncDef { .. }) { "async def" } else { "def" };
            let _ = writeln!(o, "{pad}{kw} {name}({}):", params.join(", "));
            write_body(o, body, ind);
        }
        Stmt::Return(v) => {
            let _ = writeln!(o, "{pad}return {}", v.pretty(ind + 7));
        }
        Stmt::Raise(v) => {
            let _ = writeln!(o, "{pad}raise {}", v.render());
        }
        Stmt::Expr(v) => {
            let _ = writeln!(o, "{pad}{}", v.pretty(ind));
        }
        Stmt::Comment(c) => {
            for line in c.lines() {
                let _ = writeln!(o, "{pad}# {line}");
            }
        }
        Stmt::Blank => o.push('\n'),
        Stmt::If { test, body, orelse } => {
            let _ = writeln!(o, "{pad}if {}:", test.pretty(ind + 3));
            write_body(o, body, ind);
            write_else(o, orelse, ind);
        }
        Stmt::While { test, body } => {
            let _ = writeln!(o, "{pad}while {}:", test.pretty(ind + 6));
            write_body(o, body, ind);
        }
        Stmt::For { target, iter, body } => {
            let _ = writeln!(o, "{pad}for {target} in {}:", iter.pretty(ind + 8 + target.len()));
            write_body(o, body, ind);
        }
        Stmt::Try { body, handler, finalbody } => {
            let _ = writeln!(o, "{pad}try:");
            write_body(o, body, ind);
            if let Some((n, h)) = handler {
                let _ = writeln!(o, "{pad}except Exception as {n}:");
                write_body(o, h, ind);
            }
            if !finalbody.is_empty() || handler.is_none() {
                let _ = writeln!(o, "{pad}finally:");
                write_body(o, finalbody, ind);
            }
        }
        Stmt::Break => {
            let _ = writeln!(o, "{pad}break");
        }
        Stmt::Continue => {
            let _ = writeln!(o, "{pad}continue");
        }
        Stmt::Nonlocal(names) => {
            let _ = writeln!(o, "{pad}nonlocal {}", names.join(", "));
        }
    }
}

/// A block body; an empty body prints `pass`.
fn write_body(o: &mut String, body: &[Stmt], ind: usize) {
    if body.iter().all(|s| matches!(s, Stmt::Comment(_) | Stmt::Blank)) {
        let _ = writeln!(o, "{}pass", " ".repeat(ind + 4));
    }
    for b in body {
        write_stmt(o, b, ind + 4);
    }
}

/// `else:` / `elif` chain (an `else` holding only an `if` prints as `elif`).
fn write_else(o: &mut String, orelse: &[Stmt], ind: usize) {
    if orelse.is_empty() {
        return;
    }
    let pad = " ".repeat(ind);
    if let [Stmt::If { test, body, orelse: rest }] = orelse {
        let _ = writeln!(o, "{pad}elif {}:", test.pretty(ind + 5));
        write_body(o, body, ind);
        write_else(o, rest, ind);
    } else {
        let _ = writeln!(o, "{pad}else:");
        write_body(o, orelse, ind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_and_nesting() {
        assert_eq!(str_lit("a\"b\\\n\u{1}é"), "\"a\\\"b\\\\\\n\\x01é\"");
        assert_eq!(num(3.0).render(), "3");
        assert_eq!(num(0.5).render(), "0.5");
        assert_eq!(Py::Float(1e21).render(), "1e21");
        assert_eq!(attr(num(1.0), "x").render(), "(1).x");
        let l = Py::Lambda { params: vec![("v_x".into(), Some(name("J.U")))], rest: true, body: Box::new(Py::Not(Box::new(name("v_x")))) };
        assert_eq!(l.render(), "(lambda v_x=J.U, *_: (not v_x))");
        assert_eq!(Py::Tuple(vec![Py::Int(1)]).render(), "(1,)");
    }

    #[test]
    fn control_flow_statements_print() {
        let m = module(&[Stmt::If {
            test: name("a"),
            body: vec![],
            orelse: vec![Stmt::If { test: name("b"), body: vec![Stmt::Break], orelse: vec![Stmt::Expr(name("c"))] }],
        }]);
        assert_eq!(m, "if a:\n    pass\nelif b:\n    break\nelse:\n    c\n");
        let t = module(&[Stmt::Try { body: vec![Stmt::Continue], handler: Some(("_e1".into(), vec![])), finalbody: vec![] }]);
        assert_eq!(t, "try:\n    continue\nexcept Exception as _e1:\n    pass\n");
    }

    #[test]
    fn docstring_cannot_break_out() {
        let m = module(&[Stmt::Docstring("evil \"\"\" end".into())]);
        assert_eq!(m, "\"\"\"evil \\\"\\\"\\\" end\"\"\"\n");
    }
}
