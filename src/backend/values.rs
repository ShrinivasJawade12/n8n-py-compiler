//! Lowers IR parameter values to Python: constants become literals, expressions become
//! `E(lambda c: ..., src)` / `T(...)`, secrets become `Secret("ENV_KEY")`.

use super::py::{self, call, mcall, name, Py};
use super::pyexpr::{lambda_c, ExprTranslator};
use crate::ir::{IrParam, IrTplPart, IrValue};
use serde_json::Value;
use std::collections::BTreeMap;

/// Names a generated module needs to import.
#[derive(Debug, Default, Clone)]
pub struct Uses {
    pub j: bool,
    pub o: bool,
    pub e: bool,
    pub t: bool,
    pub secret: bool,
    pub opaque: bool,
    pub helpers: bool,
}

impl Uses {
    pub fn scan(&mut self, code: &str) {
        self.j |= code.contains("J.");
        self.o |= code.contains("O.");
        self.helpers |= code.contains("H.");
    }
}

/// A problem that prevents a faithful translation of one value.
#[derive(Debug, Clone)]
pub struct Untranslatable {
    pub path: String,
    pub src: String,
    pub reason: String,
}

pub struct Lowering<'a> {
    pub uses: Uses,
    pub problems: Vec<Untranslatable>,
    /// Shared expressions (serialized AST → helper function name), from `extract_helpers`.
    pub helpers: &'a BTreeMap<String, String>,
}

pub fn json_to_py(v: &Value) -> Py {
    match v {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Py::Int(i),
            None => py::num(n.as_f64().unwrap_or(0.0)),
        },
        Value::String(s) => py::s(s),
        Value::Array(a) => Py::List(a.iter().map(json_to_py).collect()),
        Value::Object(m) => Py::Dict(m.iter().map(|(k, v)| (py::s(k), json_to_py(v))).collect()),
    }
}

impl<'a> Lowering<'a> {
    pub fn new(helpers: &'a BTreeMap<String, String>) -> Self {
        Self { uses: Uses::default(), problems: vec![], helpers }
    }

    pub fn params(&mut self, params: &[IrParam]) -> Py {
        Py::Dict(params.iter().map(|p| (py::s(&p.name), self.value(&p.name, &p.value))).collect())
    }

    pub fn value(&mut self, path: &str, v: &IrValue) -> Py {
        match v {
            IrValue::Const { v } => json_to_py(v),
            IrValue::Secret { key } => {
                self.uses.secret = true;
                call(name("Secret"), vec![py::s(key)])
            }
            IrValue::List { items } => Py::List(items.iter().enumerate().map(|(i, x)| self.value(&format!("{path}[{i}]"), x)).collect()),
            IrValue::Map { entries } => {
                Py::Dict(entries.iter().map(|p| (py::s(&p.name), self.value(&format!("{path}.{}", p.name), &p.value))).collect())
            }
            IrValue::Expr { src, expr, .. } => {
                let key = serde_json::to_string(expr).unwrap_or_default();
                let f = if let Some(h) = self.helpers.get(&key) {
                    self.uses.helpers = true;
                    name(&format!("H.{h}"))
                } else {
                    match ExprTranslator::new().expr(expr) {
                        Ok(body) => lambda_c(body),
                        Err(reason) => return self.opaque(path, src, &reason),
                    }
                };
                self.uses.e = true;
                let out = call(name("E"), vec![f, py::s(src)]);
                self.uses.scan(&out.render());
                out
            }
            IrValue::Template { src, parts, .. } => {
                let mut ps = vec![];
                for p in parts {
                    match p {
                        IrTplPart::Lit { v } => ps.push(py::s(v)),
                        IrTplPart::Expr { expr } => match ExprTranslator::new().expr(expr) {
                            Ok(x) => ps.push(x),
                            Err(reason) => return self.opaque(path, src, &reason),
                        },
                    }
                }
                self.uses.t = true;
                let out = call(name("T"), vec![lambda_c(mcall("J", "n8n_template", vec![Py::List(ps)])), py::s(src)]);
                self.uses.scan(&out.render());
                out
            }
            IrValue::Opaque { src, reason } => self.opaque(path, src, reason),
        }
    }

    fn opaque(&mut self, path: &str, src: &str, reason: &str) -> Py {
        self.problems.push(Untranslatable { path: path.into(), src: src.into(), reason: reason.into() });
        self.uses.opaque = true;
        call(name("Opaque"), vec![py::s(src), py::s(reason)])
    }
}
