//! Code-node JavaScript → Python.
//!
//! Every JavaScript function becomes a Python `def` (never a `lambda`), so assignments,
//! `await` and statements work inside callbacks. Values keep JavaScript semantics through the
//! runtime helpers (`J` = runtime.jsvalues, `O` = runtime.jsobjects).
//!
//! Scoping: every JavaScript binding gets a Python name that is unique in the whole program
//! (`v_total`, `v_total_2`, …), so JavaScript block scoping and shadowing map onto Python's
//! function scoping without collisions. A nested function that assigns an outer binding
//! declares it `nonlocal`. A closure that reads a per-iteration loop binding (`const`/`let`
//! declared inside a loop and never reassigned) captures its current value as a keyword-only
//! default, reproducing JavaScript's per-iteration bindings.
//!
//! Anything outside the supported subset is an error with a reason; nothing is guessed.

use super::ast::*;
use crate::backend::py::{self, call, mcall, name, Py, Stmt};
use crate::backend::pyexpr::{py_ident, DOLLAR};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    AllItems,
    EachItem,
}

/// Module-level statements for a Code node: regex constants and `async def body(c)`.
pub struct Translated {
    pub module: Vec<Stmt>,
}

/// JavaScript globals the runtime implements (`O.GLOBALS[name]`).
pub const CODE_GLOBALS: &[&str] = &[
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
    "isFinite",
    "encodeURIComponent",
    "decodeURIComponent",
    "encodeURI",
    "decodeURI",
    "DateTime",
    "Date",
    "NaN",
    "Infinity",
    "Set",
    "Map",
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "ReferenceError",
    "RegExp",
    "Promise",
    "Buffer",
    "console",
    "setTimeout",
    "clearTimeout",
    "structuredClone",
    "atob",
    "btoa",
    "$if",
    "$ifEmpty",
    "$max",
    "$min",
];

/// Constructors usable with `new`.
const NEW_OK: &[&str] =
    &["Date", "Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError", "Set", "Map", "RegExp", "Promise", "Array", "Object"];

/// Real globals we deliberately do not emulate: using one is a compile-time error.
const UNSUPPORTED_GLOBALS: &[&str] = &[
    "require",
    "fetch",
    "process",
    "globalThis",
    "window",
    "document",
    "module",
    "exports",
    "Intl",
    "Symbol",
    "WeakMap",
    "WeakSet",
    "WeakRef",
    "Proxy",
    "Reflect",
    "BigInt",
    "setInterval",
    "clearInterval",
    "setImmediate",
    "queueMicrotask",
    "TextEncoder",
    "TextDecoder",
    "URL",
    "URLSearchParams",
    "crypto",
    "eval",
    "Function",
    "XMLHttpRequest",
    "Uint8Array",
    "ArrayBuffer",
    "DataView",
    "Blob",
    "FormData",
    "AbortController",
    "escape",
    "unescape",
    "luxon",
    "moment",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VK {
    Var,
    Let,
    Const,
    Func,
    Param,
    Catch,
    Implicit,
}

struct Var {
    js: String,
    py: String,
    f: usize,
    kind: VK,
    loop_bound: bool,
    emitted: bool,
}

struct Scope {
    names: Vec<(String, usize)>,
    func: bool,
    in_loop: bool,
}

#[derive(Default)]
struct FnCtx {
    nonlocals: BTreeSet<String>,
    captures: BTreeSet<String>,
    is_async: bool,
    /// Loop / switch nesting, innermost last (`true` = switch).
    brk: Vec<bool>,
}

struct Tr {
    vars: Vec<Var>,
    scopes: Vec<Scope>,
    fns: Vec<FnCtx>,
    counts: HashMap<String, usize>,
    tmp: usize,
    /// Function definitions hoisted out of the expression being translated; emitted just
    /// before the statement that contains it (definitions have no side effects).
    pre: Vec<Stmt>,
    consts: Vec<Stmt>,
    regexes: usize,
    assigned: HashSet<String>,
    prelude: Vec<Stmt>,
    mode: Mode,
}

type R<T> = Result<T, String>;

pub fn translate(src: &str, mode: Mode) -> R<Translated> {
    let prog = super::parser::parse_program(src).map_err(|e| {
        let (l, c) = super::parser::line_col(src, e.pos);
        format!("JavaScript syntax error at line {l}, column {c}: {}", e.message)
    })?;
    let mut assigned = HashSet::new();
    for s in &prog {
        assigned_s(s, &mut assigned);
    }
    let mut t = Tr {
        vars: vec![],
        scopes: vec![],
        fns: vec![FnCtx { is_async: true, ..Default::default() }],
        counts: HashMap::new(),
        tmp: 0,
        pre: vec![],
        consts: vec![],
        regexes: 0,
        assigned,
        prelude: vec![],
        mode,
    };
    t.scopes.push(Scope { names: vec![], func: true, in_loop: false });
    let mut vars = vec![];
    var_names(&prog, &mut vars);
    let mut hoisted = vec![];
    for v in vars {
        if t.lookup_here(&v).is_none() {
            let i = t.declare(&v, VK::Var);
            t.vars[i].emitted = true;
            hoisted.push(Stmt::Assign(t.vars[i].py.clone(), name("J.U")));
        }
    }
    let body = t.block_items(&prog)?;
    let mut all = std::mem::take(&mut t.prelude);
    all.extend(hoisted);
    all.extend(body);
    let mut module = std::mem::take(&mut t.consts);
    if !module.is_empty() {
        module.push(Stmt::Blank);
    }
    module.push(Stmt::AsyncDef { name: "body".into(), params: vec!["c".into()], body: all });
    Ok(Translated { module })
}

// ---------------------------------------------------------------- pre-passes

fn pat_names(p: &Pat, out: &mut Vec<String>) {
    match p {
        Pat::Ident(n) => out.push(n.clone()),
        Pat::Expr(_) => {}
        Pat::Obj { props, rest } => {
            for (_, p, _) in props {
                pat_names(p, out);
            }
            if let Some(r) = rest {
                pat_names(r, out);
            }
        }
        Pat::Arr { items, rest } => {
            for (p, _) in items.iter().flatten() {
                pat_names(p, out);
            }
            if let Some(r) = rest {
                pat_names(r, out);
            }
        }
    }
}

/// `var`-declared names of a function body (not entering nested functions).
fn var_names(stmts: &[S], out: &mut Vec<String>) {
    for s in stmts {
        var_names_s(s, out);
    }
}

fn var_names_s(s: &S, out: &mut Vec<String>) {
    match s {
        S::Var(Kind::Var, d) => d.iter().for_each(|(p, _)| pat_names(p, out)),
        S::If(_, a, b) => {
            var_names_s(a, out);
            if let Some(b) = b {
                var_names_s(b, out);
            }
        }
        S::Block(b) => var_names(b, out),
        S::For { init, body, .. } => {
            if let Some(ForInit::Var(Kind::Var, d)) = init {
                d.iter().for_each(|(p, _)| pat_names(p, out));
            }
            var_names_s(body, out);
        }
        S::ForOf { kind, pat, body, .. } => {
            if *kind == Some(Kind::Var) {
                pat_names(pat, out);
            }
            var_names_s(body, out);
        }
        S::While(_, b) | S::DoWhile(b, _) | S::Labeled(_, b) => var_names_s(b, out),
        S::Try { block, handler, finalizer, .. } => {
            var_names(block, out);
            if let Some(h) = handler {
                var_names(h, out);
            }
            if let Some(f) = finalizer {
                var_names(f, out);
            }
        }
        S::Switch(_, cases) => cases.iter().for_each(|(_, b)| var_names(b, out)),
        _ => {}
    }
}

/// Names assigned anywhere after their declaration (assignment, update, for-of over an
/// existing binding). Used to decide which closures may capture by value.
fn assigned_s(s: &S, out: &mut HashSet<String>) {
    match s {
        S::Var(_, d) => d.iter().for_each(|(p, e)| {
            assigned_pat_defaults(p, out);
            if let Some(e) = e {
                assigned_e(e, out);
            }
        }),
        S::Expr(e) | S::Throw(e) => assigned_e(e, out),
        S::Return(e) => {
            if let Some(e) = e {
                assigned_e(e, out);
            }
        }
        S::If(t, a, b) => {
            assigned_e(t, out);
            assigned_s(a, out);
            if let Some(b) = b {
                assigned_s(b, out);
            }
        }
        S::Block(b) => b.iter().for_each(|s| assigned_s(s, out)),
        S::For { init, test, update, body } => {
            match init {
                Some(ForInit::Var(_, d)) => d.iter().for_each(|(_, e)| {
                    if let Some(e) = e {
                        assigned_e(e, out);
                    }
                }),
                Some(ForInit::Expr(e)) => assigned_e(e, out),
                None => {}
            }
            // The update clause (`i++`) is deliberately not counted: JavaScript copies a
            // `let` loop variable into a fresh binding per iteration *before* the update
            // runs, so a closure made in the body sees that iteration's value and may
            // capture it by value.
            if let Some(e) = test {
                assigned_e(e, out);
            }
            if let Some(u) = update {
                let mut declared = vec![];
                if let Some(ForInit::Var(Kind::Let | Kind::Const, d)) = init {
                    d.iter().for_each(|(p, _)| pat_names(p, &mut declared));
                }
                let mut upd = HashSet::new();
                assigned_e(u, &mut upd);
                out.extend(upd.into_iter().filter(|n| !declared.contains(n)));
            }
            assigned_s(body, out);
        }
        S::ForOf { kind, pat, iter, body, .. } => {
            if kind.is_none() {
                let mut v = vec![];
                pat_names(pat, &mut v);
                out.extend(v);
            }
            assigned_e(iter, out);
            assigned_s(body, out);
        }
        S::While(e, b) | S::DoWhile(b, e) => {
            assigned_e(e, out);
            assigned_s(b, out);
        }
        S::Labeled(_, b) => assigned_s(b, out),
        S::Try { block, handler, finalizer, .. } => {
            for b in [Some(block), handler.as_ref(), finalizer.as_ref()].into_iter().flatten() {
                b.iter().for_each(|s| assigned_s(s, out));
            }
        }
        S::Func(f) => assigned_f(f, out),
        S::Switch(d, cases) => {
            assigned_e(d, out);
            for (t, b) in cases {
                if let Some(t) = t {
                    assigned_e(t, out);
                }
                b.iter().for_each(|s| assigned_s(s, out));
            }
        }
        S::Break(_) | S::Continue(_) | S::Empty | S::Class => {}
    }
}

fn assigned_pat_defaults(p: &Pat, out: &mut HashSet<String>) {
    match p {
        Pat::Obj { props, .. } => props.iter().for_each(|(_, p, d)| {
            assigned_pat_defaults(p, out);
            if let Some(d) = d {
                assigned_e(d, out);
            }
        }),
        Pat::Arr { items, .. } => items.iter().flatten().for_each(|(p, d)| {
            assigned_pat_defaults(p, out);
            if let Some(d) = d {
                assigned_e(d, out);
            }
        }),
        Pat::Expr(e) => assigned_e(e, out),
        Pat::Ident(_) => {}
    }
}

fn assigned_f(f: &Func, out: &mut HashSet<String>) {
    for p in &f.params {
        assigned_pat_defaults(&p.pat, out);
        if let Some(d) = &p.default {
            assigned_e(d, out);
        }
    }
    match &f.body {
        Body::Expr(e) => assigned_e(e, out),
        Body::Block(b) => b.iter().for_each(|s| assigned_s(s, out)),
    }
}

fn assigned_e(e: &E, out: &mut HashSet<String>) {
    match e {
        E::Assign { target, value, .. } => {
            let mut v = vec![];
            pat_names(target, &mut v);
            out.extend(v);
            assigned_pat_defaults(target, out);
            assigned_e(value, out);
        }
        E::Update { target, .. } => {
            if let E::Ident(n) = &**target {
                out.insert(n.clone());
            }
            assigned_e(target, out);
        }
        E::Tpl(parts) => parts.iter().for_each(|p| {
            if let TplPart::Expr(e) = p {
                assigned_e(e, out)
            }
        }),
        E::Array(xs) | E::Seq(xs) => xs.iter().for_each(|x| assigned_e(x, out)),
        E::Object(props) => props.iter().for_each(|p| match p {
            Prop::KV(k, v) => {
                if let PropKey::Computed(k) = k {
                    assigned_e(k, out);
                }
                assigned_e(v, out);
            }
            Prop::Spread(v) => assigned_e(v, out),
            Prop::Accessor => {}
        }),
        E::Spread(x) | E::Unary(_, x) | E::Await(x) | E::Member(x, _, _) => assigned_e(x, out),
        E::Index(a, b, _) | E::Binary(_, a, b) => {
            assigned_e(a, out);
            assigned_e(b, out);
        }
        E::Call(f, args, _) | E::New(f, args) => {
            assigned_e(f, out);
            args.iter().for_each(|a| assigned_e(a, out));
        }
        E::Cond(a, b, c) => {
            assigned_e(a, out);
            assigned_e(b, out);
            assigned_e(c, out);
        }
        E::Func(f) => assigned_f(f, out),
        E::CoverInit(_, d) => assigned_e(d, out),
        _ => {}
    }
}

/// Does a loop body contain a `continue` for this loop (not entering nested loops/functions)?
fn has_continue(stmts: &[S]) -> bool {
    stmts.iter().any(has_continue_s)
}

fn has_continue_s(s: &S) -> bool {
    match s {
        S::Continue(_) => true,
        S::If(_, a, b) => has_continue_s(a) || b.as_deref().is_some_and(has_continue_s),
        S::Block(b) => has_continue(b),
        S::Labeled(_, b) => has_continue_s(b),
        S::Try { block, handler, finalizer, .. } => {
            has_continue(block) || handler.as_deref().is_some_and(has_continue) || finalizer.as_deref().is_some_and(has_continue)
        }
        S::Switch(_, cases) => cases.iter().any(|(_, b)| has_continue(b)),
        _ => false,
    }
}

fn is_undef(py: &str) -> Py {
    name(&format!("({py} is J.U)"))
}

fn as_block(s: &S) -> &[S] {
    match s {
        S::Block(b) => b,
        other => std::slice::from_ref(other),
    }
}

impl Tr {
    // ------------------------------------------------------------ names & scopes
    fn fresh(&mut self, p: &str) -> String {
        self.tmp += 1;
        format!("{p}{}", self.tmp)
    }

    fn cur_f(&self) -> usize {
        self.fns.len() - 1
    }

    fn py_name(&mut self, js: &str) -> String {
        let base = format!("v_{}", py_ident(js));
        let n = self.counts.entry(base.clone()).or_insert(0);
        *n += 1;
        if *n == 1 {
            base
        } else {
            format!("{base}_{n}")
        }
    }

    fn lookup(&self, js: &str) -> Option<usize> {
        for s in self.scopes.iter().rev() {
            if let Some((_, i)) = s.names.iter().rev().find(|(n, _)| n == js) {
                return Some(*i);
            }
        }
        None
    }

    fn lookup_here(&self, js: &str) -> Option<usize> {
        self.scopes.last().and_then(|s| s.names.iter().rev().find(|(n, _)| n == js).map(|(_, i)| *i))
    }

    /// Declare in the innermost scope (or reuse an existing binding of that scope).
    fn declare(&mut self, js: &str, kind: VK) -> usize {
        if let Some(i) = self.lookup_here(js) {
            return i;
        }
        let py = self.py_name(js);
        let loop_bound = self.scopes.last().is_some_and(|s| s.in_loop);
        let i = self.vars.len();
        self.vars.push(Var { js: js.into(), py, f: self.cur_f(), kind, loop_bound, emitted: false });
        if let Some(s) = self.scopes.last_mut() {
            s.names.push((js.into(), i));
        }
        i
    }

    fn push_scope(&mut self, in_loop: bool) {
        let inherited = self.scopes.last().is_some_and(|s| s.in_loop && !s.func) || self.scopes.last().is_some_and(|s| s.in_loop);
        self.scopes.push(Scope { names: vec![], func: false, in_loop: in_loop || inherited });
    }

    fn read_var(&mut self, i: usize) -> Py {
        let cur = self.cur_f();
        let v = &self.vars[i];
        if v.f < cur && v.loop_bound && v.emitted && matches!(v.kind, VK::Let | VK::Const | VK::Catch) && !self.assigned.contains(&v.js) {
            let (f, py) = (v.f, v.py.clone());
            for k in f + 1..=cur {
                self.fns[k].captures.insert(py.clone());
            }
            return name(&py);
        }
        name(&v.py)
    }

    /// Python name to assign for JS identifier `js` (an existing binding).
    fn write_target(&mut self, js: &str) -> R<String> {
        let i = match self.lookup(js) {
            Some(i) => i,
            None => {
                if js.starts_with('$') || CODE_GLOBALS.contains(&js) || UNSUPPORTED_GLOBALS.contains(&js) {
                    return Err(format!("assignment to global '{js}' is not supported"));
                }
                // Sloppy-mode implicit global: a binding of the top-level body.
                let py = self.py_name(js);
                let idx = self.vars.len();
                self.vars.push(Var { js: js.into(), py: py.clone(), f: 0, kind: VK::Implicit, loop_bound: false, emitted: true });
                self.scopes[0].names.push((js.into(), idx));
                self.prelude.push(Stmt::Assign(py, name("J.U")));
                idx
            }
        };
        let v = &self.vars[i];
        if v.kind == VK::Const {
            return Err(format!("assignment to constant variable '{js}'"));
        }
        let (f, py) = (v.f, v.py.clone());
        if f < self.cur_f() {
            self.fns.last_mut().expect("fn").nonlocals.insert(py.clone());
        }
        Ok(py)
    }

    /// Python name for a declaration's binding (already declared in this or an outer scope).
    fn decl_target(&mut self, js: &str, kind: VK) -> R<String> {
        let i = match (kind, self.lookup(js)) {
            (VK::Var, Some(i)) => i,
            _ => match self.lookup_here(js) {
                Some(i) => i,
                None => self.declare(js, kind),
            },
        };
        self.vars[i].emitted = true;
        let (f, py) = (self.vars[i].f, self.vars[i].py.clone());
        if f < self.cur_f() {
            self.fns.last_mut().expect("fn").nonlocals.insert(py.clone());
        }
        Ok(py)
    }

    fn predeclare_block(&mut self, stmts: &[S]) {
        for s in stmts {
            match s {
                S::Var(k @ (Kind::Let | Kind::Const), d) => {
                    let mut names = vec![];
                    d.iter().for_each(|(p, _)| pat_names(p, &mut names));
                    for n in names {
                        self.declare(&n, if *k == Kind::Let { VK::Let } else { VK::Const });
                    }
                }
                S::Func(f) => {
                    if let Some(n) = &f.name {
                        self.declare(n, VK::Func);
                    }
                }
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------------ blocks
    fn block(&mut self, stmts: &[S], in_loop: bool) -> R<Vec<Stmt>> {
        self.push_scope(in_loop);
        let r = self.block_items(stmts);
        self.scopes.pop();
        r
    }

    fn block_items(&mut self, stmts: &[S]) -> R<Vec<Stmt>> {
        self.predeclare_block(stmts);
        let mut out = vec![];
        // Function declarations are hoisted to the top of their block.
        for s in stmts {
            if let S::Func(f) = s {
                let n = f.name.clone().ok_or("function declaration without a name")?;
                let i = self.lookup_here(&n).ok_or("internal: undeclared function")?;
                let py = self.vars[i].py.clone();
                let saved = std::mem::take(&mut self.pre);
                let d = self.function(f, &py, None)?;
                out.extend(std::mem::replace(&mut self.pre, saved));
                out.push(d);
                self.vars[i].emitted = true;
            }
        }
        for s in stmts {
            if matches!(s, S::Func(_)) {
                continue;
            }
            out.extend(self.stmt_with_pre(s)?);
        }
        Ok(out)
    }

    fn stmt_with_pre(&mut self, s: &S) -> R<Vec<Stmt>> {
        let saved = std::mem::take(&mut self.pre);
        let body = self.stmt(s);
        let mut out = std::mem::replace(&mut self.pre, saved);
        out.extend(body?);
        Ok(out)
    }

    // -------------------------------------------------------------- functions
    /// Translate a function into a `def` named `def_name`. `self_name` is a named function
    /// expression's own name, visible inside it.
    fn function(&mut self, f: &Func, def_name: &str, self_name: Option<&str>) -> R<Stmt> {
        if f.generator {
            return Err("generator functions are not supported".into());
        }
        self.fns.push(FnCtx { is_async: f.is_async, ..Default::default() });
        self.scopes.push(Scope { names: vec![], func: true, in_loop: false });
        let r = self.function_inner(f, def_name, self_name);
        self.scopes.pop();
        let ctx = self.fns.pop().expect("fn");
        let (mut params, prologue, has_rest, param_names, body) = r?;
        if !has_rest {
            params.push("*_".into());
        }
        for c in &ctx.captures {
            params.push(format!("{c}={c}"));
        }
        let mut full = vec![];
        let nl: Vec<String> = ctx.nonlocals.iter().filter(|n| !param_names.contains(*n) && !ctx.captures.contains(*n)).cloned().collect();
        if !nl.is_empty() {
            full.push(Stmt::Nonlocal(nl));
        }
        full.extend(prologue);
        full.extend(body);
        Ok(if f.is_async {
            Stmt::AsyncDef { name: def_name.into(), params, body: full }
        } else {
            Stmt::Def { name: def_name.into(), params, body: full }
        })
    }

    #[allow(clippy::type_complexity)]
    fn function_inner(
        &mut self,
        f: &Func,
        def_name: &str,
        self_name: Option<&str>,
    ) -> R<(Vec<String>, Vec<Stmt>, bool, BTreeSet<String>, Vec<Stmt>)> {
        if let Some(n) = self_name {
            let i = self.vars.len();
            let fidx = self.cur_f() - 1;
            self.vars.push(Var { js: n.into(), py: def_name.into(), f: fidx, kind: VK::Func, loop_bound: false, emitted: true });
            if let Some(s) = self.scopes.last_mut() {
                s.names.push((n.into(), i));
            }
        }
        let mut params = vec![];
        let mut prologue = vec![];
        let mut names = BTreeSet::new();
        let mut has_rest = false;
        for p in &f.params {
            if p.rest {
                has_rest = true;
                match &p.pat {
                    Pat::Ident(n) => {
                        let i = self.declare(n, VK::Param);
                        self.vars[i].emitted = true;
                        let py = self.vars[i].py.clone();
                        params.push(format!("*{py}"));
                        prologue.push(Stmt::Assign(py.clone(), call(name("list"), vec![name(&py)])));
                        names.insert(py);
                    }
                    other => {
                        let t = self.fresh("_p");
                        params.push(format!("*{t}"));
                        let mut ns = vec![];
                        pat_names(other, &mut ns);
                        for n in ns {
                            self.declare(&n, VK::Param);
                        }
                        self.destructure(other, call(name("list"), vec![name(&t)]), Some(VK::Param), &mut prologue)?;
                    }
                }
                continue;
            }
            match &p.pat {
                Pat::Ident(n) => {
                    let i = self.declare(n, VK::Param);
                    self.vars[i].emitted = true;
                    let py = self.vars[i].py.clone();
                    params.push(format!("{py}=J.U"));
                    if let Some(d) = &p.default {
                        let dv = self.expr(d)?;
                        prologue.push(Stmt::If { test: is_undef(&py), body: vec![Stmt::Assign(py.clone(), dv)], orelse: vec![] });
                    }
                    names.insert(py);
                }
                other => {
                    let t = self.fresh("_p");
                    params.push(format!("{t}=J.U"));
                    let mut ns = vec![];
                    pat_names(other, &mut ns);
                    for n in ns {
                        self.declare(&n, VK::Param);
                    }
                    let src = self.with_default(name(&t), &p.default, &mut prologue)?;
                    self.destructure(other, src, Some(VK::Param), &mut prologue)?;
                }
            }
        }
        let body = match &f.body {
            Body::Expr(e) => {
                let saved = std::mem::take(&mut self.pre);
                let v = self.expr(e);
                let mut out = std::mem::replace(&mut self.pre, saved);
                out.push(Stmt::Return(v?));
                out
            }
            Body::Block(stmts) => {
                let mut vars = vec![];
                var_names(stmts, &mut vars);
                let mut out = vec![];
                for v in vars {
                    if self.lookup_here(&v).is_none() {
                        let i = self.declare(&v, VK::Var);
                        self.vars[i].emitted = true;
                        out.push(Stmt::Assign(self.vars[i].py.clone(), name("J.U")));
                    }
                }
                out.extend(self.block_items(stmts)?);
                out
            }
        };
        // The prologue's hoisted definitions (defaults containing closures) were collected in
        // `pre` by `expr`; keep them before the prologue statements.
        let mut pro = std::mem::take(&mut self.pre);
        pro.extend(prologue);
        Ok((params, pro, has_rest, names, body))
    }

    /// Hoist a function expression; the expression value is the def's name.
    fn func_expr(&mut self, f: &Func) -> R<Py> {
        let def_name = match &f.name {
            Some(n) => format!("_f_{}_{}", py_ident(n), {
                self.tmp += 1;
                self.tmp
            }),
            None => self.fresh("_f"),
        };
        let saved = std::mem::take(&mut self.pre);
        let d = self.function(f, &def_name, f.name.as_deref().filter(|_| !f.arrow));
        let inner_pre = std::mem::replace(&mut self.pre, saved);
        self.pre.extend(inner_pre);
        self.pre.push(d?);
        Ok(name(&def_name))
    }

    // ------------------------------------------------------------- statements
    fn stmt(&mut self, s: &S) -> R<Vec<Stmt>> {
        Ok(match s {
            S::Empty | S::Func(_) => vec![],
            S::Expr(E::Str(_)) => vec![], // directives such as 'use strict'
            S::Expr(e) => self.expr_stmt(e)?,
            S::Var(k, decls) => self.var_decl(*k, decls)?,
            S::Block(b) => self.block(b, false)?,
            S::If(t, a, b) => {
                let test = self.test(t)?;
                let body = self.block(as_block(a), false)?;
                let orelse = match b {
                    Some(b) => match &**b {
                        S::If(..) => self.stmt_with_pre(b)?,
                        other => self.block(as_block(other), false)?,
                    },
                    None => vec![],
                };
                vec![Stmt::If { test, body, orelse }]
            }
            S::For { init, test, update, body } => self.for_loop(init, test, update, body)?,
            S::ForOf { kind, pat, iter, body, is_in } => self.for_of(*kind, pat, iter, body, *is_in)?,
            S::While(t, b) => {
                let test = self.test(t)?;
                self.fns.last_mut().expect("fn").brk.push(false);
                let body = self.block(as_block(b), true);
                self.fns.last_mut().expect("fn").brk.pop();
                vec![Stmt::While { test, body: body? }]
            }
            S::DoWhile(b, t) => {
                let flag = self.fresh("_first");
                let test = self.test(t)?;
                self.fns.last_mut().expect("fn").brk.push(false);
                let body = self.block(as_block(b), true);
                self.fns.last_mut().expect("fn").brk.pop();
                let mut w = vec![Stmt::Assign(flag.clone(), Py::Bool(false))];
                w.extend(body?);
                vec![
                    Stmt::Assign(flag.clone(), Py::Bool(true)),
                    Stmt::While { test: name(&format!("{flag} or {}", test.render())), body: w },
                ]
            }
            S::Return(e) => {
                let v = match e {
                    Some(e) => self.expr(e)?,
                    None => name("J.U"),
                };
                vec![Stmt::Return(v)]
            }
            S::Break(Some(_)) | S::Continue(Some(_)) | S::Labeled(..) => return Err("labelled statements are not supported".into()),
            S::Break(None) => {
                if self.fns.last().expect("fn").brk.is_empty() {
                    return Err("'break' outside a loop".into());
                }
                vec![Stmt::Break]
            }
            S::Continue(None) => match self.fns.last().expect("fn").brk.last() {
                Some(true) => return Err("'continue' inside 'switch' is not supported".into()),
                Some(false) => vec![Stmt::Continue],
                None => return Err("'continue' outside a loop".into()),
            },
            S::Throw(e) => vec![Stmt::Raise(mcall("J", "throw_", vec![self.expr(e)?]))],
            S::Try { block, param, handler, finalizer } => {
                let body = self.block(block, false)?;
                let handler = match handler {
                    Some(h) => {
                        let ev = self.fresh("_e");
                        self.push_scope(false);
                        let mut hs = vec![];
                        let r = (|| -> R<()> {
                            let caught = mcall("J", "caught", vec![name(&ev)]);
                            match param {
                                Some(Pat::Ident(n)) => {
                                    let i = self.declare(n, VK::Catch);
                                    self.vars[i].emitted = true;
                                    hs.push(Stmt::Assign(self.vars[i].py.clone(), caught));
                                }
                                Some(p) => {
                                    let mut ns = vec![];
                                    pat_names(p, &mut ns);
                                    for n in ns {
                                        self.declare(&n, VK::Catch);
                                    }
                                    self.destructure(p, caught, Some(VK::Catch), &mut hs)?;
                                }
                                None => hs.push(Stmt::Expr(caught)),
                            }
                            hs.extend(self.block_items(h)?);
                            Ok(())
                        })();
                        self.scopes.pop();
                        r?;
                        Some((ev, hs))
                    }
                    None => None,
                };
                let finalbody = match finalizer {
                    Some(f) => self.block(f, false)?,
                    None => vec![],
                };
                vec![Stmt::Try { body, handler, finalbody }]
            }
            S::Switch(d, cases) => self.switch(d, cases)?,
            S::Class => return Err("classes are not supported".into()),
        })
    }

    fn var_decl(&mut self, k: Kind, decls: &[(Pat, Option<E>)]) -> R<Vec<Stmt>> {
        let vk = match k {
            Kind::Var => VK::Var,
            Kind::Let => VK::Let,
            Kind::Const => VK::Const,
        };
        let mut out = vec![];
        for (pat, init) in decls {
            let saved = std::mem::take(&mut self.pre);
            let mut one = vec![];
            let r = (|| -> R<()> {
                match (pat, init) {
                    (Pat::Ident(n), None) => {
                        if k != Kind::Var {
                            let py = self.decl_target(n, vk)?;
                            one.push(Stmt::Assign(py, name("J.U")));
                        }
                    }
                    (Pat::Ident(n), Some(e)) => {
                        let v = self.expr(e)?;
                        let py = self.decl_target(n, vk)?;
                        one.push(Stmt::Assign(py, v));
                    }
                    (p, Some(e)) => {
                        let v = self.expr(e)?;
                        self.destructure(p, v, Some(vk), &mut one)?;
                    }
                    (_, None) => return Err("destructuring declaration needs an initializer".into()),
                }
                Ok(())
            })();
            out.extend(std::mem::replace(&mut self.pre, saved));
            r?;
            out.extend(one);
        }
        Ok(out)
    }

    fn for_loop(&mut self, init: &Option<ForInit>, test: &Option<E>, update: &Option<E>, body: &S) -> R<Vec<Stmt>> {
        self.push_scope(true);
        let r = (|| -> R<Vec<Stmt>> {
            let mut out = vec![];
            match init {
                Some(ForInit::Var(k, decls)) => {
                    if *k != Kind::Var {
                        self.predeclare_block(&[S::Var(*k, decls.clone())]);
                    }
                    out.extend(self.var_decl(*k, decls)?);
                }
                Some(ForInit::Expr(e)) => out.extend(self.expr_stmt(e)?),
                None => {}
            }
            let test_py = match test {
                Some(t) => Some(self.test(t)?),
                None => None,
            };
            let upd = match update {
                Some(u) => Some(self.expr_stmt(u)?),
                None => None,
            };
            self.fns.last_mut().expect("fn").brk.push(false);
            let b = self.block(as_block(body), true);
            self.fns.last_mut().expect("fn").brk.pop();
            let b = b?;
            match upd {
                Some(u) if has_continue(as_block(body)) => {
                    let flag = self.fresh("_cont");
                    out.push(Stmt::Assign(flag.clone(), Py::Bool(false)));
                    let mut w = vec![Stmt::If { test: name(&flag), body: u, orelse: vec![] }, Stmt::Assign(flag, Py::Bool(true))];
                    if let Some(t) = test_py {
                        w.push(Stmt::If { test: Py::Not(Box::new(t)), body: vec![Stmt::Break], orelse: vec![] });
                    }
                    w.extend(b);
                    out.push(Stmt::While { test: Py::Bool(true), body: w });
                }
                u => {
                    let mut w = b;
                    if let Some(u) = u {
                        w.extend(u);
                    }
                    out.push(Stmt::While { test: test_py.unwrap_or(Py::Bool(true)), body: w });
                }
            }
            Ok(out)
        })();
        self.scopes.pop();
        r
    }

    fn for_of(&mut self, kind: Option<Kind>, pat: &Pat, iter: &E, body: &S, is_in: bool) -> R<Vec<Stmt>> {
        let it = self.expr(iter)?;
        let it = mcall("O", if is_in { "for_in_keys" } else { "iter_of" }, vec![it]);
        self.push_scope(true);
        let r = (|| -> R<Vec<Stmt>> {
            let vk = kind.map(|k| match k {
                Kind::Var => VK::Var,
                Kind::Let => VK::Let,
                Kind::Const => VK::Const,
            });
            let mut pre_body = vec![];
            let target = match (vk, pat) {
                (Some(vk), Pat::Ident(n)) => self.decl_target(n, vk)?,
                (None, Pat::Ident(n)) => self.write_target(n)?,
                (vk, p) => {
                    if let Some(vk) = vk.filter(|v| *v != VK::Var) {
                        let mut ns = vec![];
                        pat_names(p, &mut ns);
                        for n in ns {
                            self.declare(&n, vk);
                        }
                    }
                    let t = self.fresh("_it");
                    self.destructure(p, name(&t), vk, &mut pre_body)?;
                    t
                }
            };
            self.fns.last_mut().expect("fn").brk.push(false);
            let b = self.block(as_block(body), true);
            self.fns.last_mut().expect("fn").brk.pop();
            pre_body.extend(b?);
            Ok(vec![Stmt::For { target, iter: it, body: pre_body }])
        })();
        self.scopes.pop();
        r
    }

    fn switch(&mut self, d: &E, cases: &[(Option<E>, Vec<S>)]) -> R<Vec<Stmt>> {
        if cases.iter().any(|(_, b)| has_continue(b)) {
            return Err("'continue' inside 'switch' is not supported".into());
        }
        let sv = self.fresh("_sw");
        let iv = self.fresh("_case");
        let mut out = vec![Stmt::Assign(sv.clone(), self.expr(d)?)];
        let default_ix = cases.iter().position(|(t, _)| t.is_none()).unwrap_or(cases.len());
        // Find the first matching case (tests evaluated in order, skipping `default`).
        let mut chain: Vec<Stmt> = vec![Stmt::Assign(iv.clone(), Py::Int(default_ix as i64))];
        for (k, (t, _)) in cases.iter().enumerate().rev() {
            if let Some(t) = t {
                let tv = self.expr(t)?;
                chain = vec![Stmt::If {
                    test: mcall("J", "strict_eq", vec![name(&sv), tv]),
                    body: vec![Stmt::Assign(iv.clone(), Py::Int(k as i64))],
                    orelse: chain,
                }];
            }
        }
        out.extend(chain);
        self.push_scope(false);
        let r = (|| -> R<Vec<Stmt>> {
            let all: Vec<S> = cases.iter().flat_map(|(_, b)| b.iter().cloned()).collect();
            self.predeclare_block(&all);
            self.fns.last_mut().expect("fn").brk.push(true);
            let mut w = vec![];
            let mut res = Ok(());
            for (k, (_, b)) in cases.iter().enumerate() {
                let mut body = vec![];
                for s in b {
                    match self.stmt_with_pre(s) {
                        Ok(x) => body.extend(x),
                        Err(e) => {
                            res = Err(e);
                            break;
                        }
                    }
                }
                w.push(Stmt::If { test: name(&format!("{iv} <= {k}")), body, orelse: vec![] });
            }
            self.fns.last_mut().expect("fn").brk.pop();
            res?;
            w.push(Stmt::Break);
            Ok(vec![Stmt::While { test: Py::Bool(true), body: w }])
        })();
        self.scopes.pop();
        out.extend(r?);
        Ok(out)
    }

    /// An expression used as a statement: assignments become plain Python assignments.
    fn expr_stmt(&mut self, e: &E) -> R<Vec<Stmt>> {
        match e {
            E::Seq(xs) => {
                let mut out = vec![];
                for x in xs {
                    out.extend(self.expr_stmt(x)?);
                }
                Ok(out)
            }
            E::Assign { op, target, value } => self.assign_stmt(op, target, value),
            E::Update { op, target, .. } => {
                let f = if *op == "++" { "inc" } else { "dec" };
                match &**target {
                    E::Ident(n) => {
                        let py = self.write_target(n)?;
                        Ok(vec![Stmt::Assign(py.clone(), mcall("J", f, vec![name(&py)]))])
                    }
                    _ => {
                        let (o, k, mut out) = self.member_parts_stmt(target)?;
                        out.push(Stmt::Expr(mcall(
                            "O",
                            "set",
                            vec![name(&o), name(&k), mcall("J", f, vec![mcall("O", "get", vec![name(&o), name(&k)])])],
                        )));
                        Ok(out)
                    }
                }
            }
            other => Ok(vec![Stmt::Expr(self.expr(other)?)]),
        }
    }

    /// Evaluate a member target's object and key into temporaries.
    fn member_parts_stmt(&mut self, target: &E) -> R<(String, String, Vec<Stmt>)> {
        let (obj, key) = self.member_parts(target)?;
        let o = self.fresh("_o");
        let k = self.fresh("_k");
        Ok((o.clone(), k.clone(), vec![Stmt::Assign(o, obj), Stmt::Assign(k, key)]))
    }

    fn member_parts(&mut self, target: &E) -> R<(Py, Py)> {
        match target {
            E::Member(o, p, false) => Ok((self.expr(o)?, py::s(p))),
            E::Index(o, i, false) => Ok((self.expr(o)?, self.expr(i)?)),
            _ => Err("invalid assignment target".into()),
        }
    }

    fn assign_stmt(&mut self, op: &str, target: &Pat, value: &E) -> R<Vec<Stmt>> {
        if op == "=" {
            return match target {
                Pat::Ident(n) => {
                    let v = self.expr(value)?;
                    Ok(vec![Stmt::Assign(self.write_target(n)?, v)])
                }
                Pat::Expr(m) => {
                    let (o, k) = self.member_parts(m)?;
                    let v = self.expr(value)?;
                    Ok(vec![Stmt::Expr(mcall("O", "set", vec![o, k, v]))])
                }
                p => {
                    let v = self.expr(value)?;
                    let mut out = vec![];
                    self.destructure(p, v, None, &mut out)?;
                    Ok(out)
                }
            };
        }
        let logical = matches!(op, "&&=" | "||=" | "??=");
        match target {
            Pat::Ident(n) => {
                let py = self.write_target(n)?;
                let v = self.expr(value)?;
                if logical {
                    return Ok(vec![Stmt::If { test: logical_test(op, name(&py)), body: vec![Stmt::Assign(py, v)], orelse: vec![] }]);
                }
                Ok(vec![Stmt::Assign(py.clone(), mcall("J", compound_fn(op)?, vec![name(&py), v]))])
            }
            Pat::Expr(m) => {
                let (o, k, mut out) = self.member_parts_stmt(m)?;
                let cur = mcall("O", "get", vec![name(&o), name(&k)]);
                let v = self.expr(value)?;
                if logical {
                    out.push(Stmt::If {
                        test: logical_test(op, cur),
                        body: vec![Stmt::Expr(mcall("O", "set", vec![name(&o), name(&k), v]))],
                        orelse: vec![],
                    });
                } else {
                    out.push(Stmt::Expr(mcall("O", "set", vec![name(&o), name(&k), mcall("J", compound_fn(op)?, vec![cur, v])])));
                }
                Ok(out)
            }
            _ => Err("invalid compound assignment target".into()),
        }
    }

    fn with_default(&mut self, v: Py, d: &Option<E>, out: &mut Vec<Stmt>) -> R<Py> {
        match d {
            None => Ok(v),
            Some(d) => {
                let t = self.fresh("_d");
                out.push(Stmt::Assign(t.clone(), v));
                let dv = self.expr(d)?;
                out.push(Stmt::If { test: is_undef(&t), body: vec![Stmt::Assign(t.clone(), dv)], orelse: vec![] });
                Ok(name(&t))
            }
        }
    }

    /// Bind `src` to a pattern. `decl` = declaration kind, or None for assignment to
    /// existing bindings.
    fn destructure(&mut self, pat: &Pat, src: Py, decl: Option<VK>, out: &mut Vec<Stmt>) -> R<()> {
        match pat {
            Pat::Ident(n) => {
                let py = match decl {
                    Some(k) => self.decl_target(n, k)?,
                    None => self.write_target(n)?,
                };
                out.push(Stmt::Assign(py, src));
            }
            Pat::Expr(m) => {
                let (o, k) = self.member_parts(m)?;
                out.push(Stmt::Expr(mcall("O", "set", vec![o, k, src])));
            }
            Pat::Obj { props, rest } => {
                let t = self.fresh("_s");
                out.push(Stmt::Assign(t.clone(), mcall("O", "destructurable", vec![src])));
                let mut keys = vec![];
                for (k, p, d) in props {
                    let key = match k {
                        PropKey::Name(s) => py::s(s),
                        PropKey::Computed(e) => {
                            let kt = self.fresh("_k");
                            let kv = self.expr(e)?;
                            out.push(Stmt::Assign(kt.clone(), mcall("J", "prop_key", vec![kv])));
                            name(&kt)
                        }
                    };
                    keys.push(key.clone());
                    let v = mcall("O", "get", vec![name(&t), key]);
                    let v = self.with_default(v, d, out)?;
                    self.destructure(p, v, decl, out)?;
                }
                if let Some(r) = rest {
                    self.destructure(r, mcall("O", "obj_rest", vec![name(&t), Py::List(keys)]), decl, out)?;
                }
            }
            Pat::Arr { items, rest } => {
                let t = self.fresh("_l");
                out.push(Stmt::Assign(t.clone(), mcall("O", "to_list", vec![src])));
                for (i, it) in items.iter().enumerate() {
                    if let Some((p, d)) = it {
                        let v = mcall("O", "at", vec![name(&t), Py::Int(i as i64)]);
                        let v = self.with_default(v, d, out)?;
                        self.destructure(p, v, decl, out)?;
                    }
                }
                if let Some(r) = rest {
                    self.destructure(r, mcall("O", "slice_from", vec![name(&t), Py::Int(items.len() as i64)]), decl, out)?;
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ expressions
    /// A condition: comparisons already return Python bools; anything else goes through
    /// JavaScript truthiness.
    fn test(&mut self, e: &E) -> R<Py> {
        let v = self.expr(e)?;
        let boolean = matches!(e, E::Unary("!", _) | E::Bool(_))
            || matches!(e, E::Binary(op, _, _) if matches!(*op, "===" | "!==" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "in" | "instanceof"));
        Ok(if boolean { v } else { mcall("J", "truthy", vec![v]) })
    }

    fn args(&mut self, args: &[E]) -> R<Py> {
        let mut xs = vec![];
        let mut spread = false;
        for a in args {
            if let E::Spread(x) = a {
                spread = true;
                xs.push(mcall("J", "Spread", vec![self.expr(x)?]));
            } else {
                xs.push(self.expr(a)?);
            }
        }
        Ok(if spread { mcall("J", "arr", vec![Py::List(xs)]) } else { Py::List(xs) })
    }

    fn expr(&mut self, e: &E) -> R<Py> {
        Ok(match e {
            E::Num(v) => py::num(*v),
            E::Str(v) => py::s(v),
            E::Bool(v) => Py::Bool(*v),
            E::Null => Py::None,
            E::Undef => name("J.U"),
            E::Ident(n) => self.ident(n)?,
            E::This => return Err("'this' is not supported (e.g. this.helpers)".into()),
            E::Tpl(parts) => {
                let mut ps = vec![];
                for p in parts {
                    ps.push(match p {
                        TplPart::Str(v) => py::s(v),
                        TplPart::Expr(e) => self.expr(e)?,
                    });
                }
                mcall("J", "tpl", vec![Py::List(ps)])
            }
            E::Regex { pattern, flags } => {
                self.regexes += 1;
                let c = format!("_RE{}", self.regexes);
                self.consts.push(Stmt::Assign(c.clone(), mcall("O", "re_spec", vec![py::s(pattern), py::s(flags)])));
                mcall("O", "re_new", vec![name(&c)])
            }
            E::Array(items) => {
                let mut xs = vec![];
                for x in items {
                    xs.push(match x {
                        E::Spread(v) => mcall("J", "Spread", vec![self.expr(v)?]),
                        v => self.expr(v)?,
                    });
                }
                mcall("J", "arr", vec![Py::List(xs)])
            }
            E::Object(props) => {
                let mut pairs = vec![];
                for p in props {
                    match p {
                        Prop::KV(k, v) => {
                            if let E::CoverInit(..) = v {
                                return Err("invalid shorthand property initializer".into());
                            }
                            let key = match k {
                                PropKey::Name(s) => py::s(s),
                                PropKey::Computed(e) => mcall("J", "prop_key", vec![self.expr(e)?]),
                            };
                            pairs.push(Py::Tuple(vec![key, self.expr(v)?]));
                        }
                        Prop::Spread(v) => pairs.push(Py::Tuple(vec![mcall("J", "Spread", vec![self.expr(v)?]), Py::None])),
                        Prop::Accessor => return Err("getters/setters are not supported".into()),
                    }
                }
                mcall("J", "obj", vec![Py::List(pairs)])
            }
            E::Spread(_) => return Err("spread outside an array, object or call".into()),
            E::Member(..) | E::Index(..) | E::Call(..) => self.chain(e)?,
            E::New(callee, args) => {
                let E::Ident(n) = &**callee else {
                    return Err("'new' with a computed or namespaced constructor is not supported".into());
                };
                if self.lookup(n).is_some() || !NEW_OK.contains(&n.as_str()) {
                    return Err(format!("'new {n}()' is not supported"));
                }
                mcall("O", "new", vec![py::s(n), self.args(args)?])
            }
            E::Unary(op, x) => self.unary(op, x)?,
            E::Update { op, prefix, target } => self.update(op, *prefix, target)?,
            E::Binary(op, l, r) => self.binary(op, l, r)?,
            E::Assign { op, target, value } => self.assign_expr(op, target, value)?,
            E::Cond(t, a, b) => Py::IfExp { test: Box::new(self.test(t)?), body: Box::new(self.expr(a)?), orelse: Box::new(self.expr(b)?) },
            E::Seq(xs) => {
                let mut v = vec![];
                for x in xs {
                    v.push(self.expr(x)?);
                }
                mcall("J", "last", v)
            }
            E::Func(f) => self.func_expr(f)?,
            E::Await(x) => {
                if !self.fns.last().expect("fn").is_async {
                    return Err("'await' outside an async function".into());
                }
                Py::Await(Box::new(mcall("J", "await_", vec![self.expr(x)?])))
            }
            E::CoverInit(..) => return Err("invalid shorthand property initializer".into()),
            E::TaggedTpl => return Err("tagged templates are not supported".into()),
            E::Class => return Err("classes are not supported".into()),
        })
    }

    fn ident(&mut self, n: &str) -> R<Py> {
        if let Some(i) = self.lookup(n) {
            return Ok(self.read_var(i));
        }
        if n == "undefined" {
            return Ok(name("J.U"));
        }
        if n == "arguments" {
            return Err("'arguments' is not supported".into());
        }
        if let Some((_, a)) = DOLLAR.iter().find(|(d, _)| *d == n) {
            return Ok(py::attr(name("c"), a));
        }
        // Code-node conveniences, bound once at the top of the body.
        let implicit = match (n, self.mode) {
            ("items", Mode::AllItems) => Some(call(py::attr(name("c"), "items_fn"), vec![])),
            ("item", Mode::EachItem) => Some(mcall("O", "get", vec![py::attr(name("c"), "input"), py::s("item")])),
            _ => None,
        };
        if let Some(init) = implicit {
            let py = self.py_name(n);
            let idx = self.vars.len();
            self.vars.push(Var { js: n.into(), py: py.clone(), f: 0, kind: VK::Implicit, loop_bound: false, emitted: true });
            self.scopes[0].names.push((n.into(), idx));
            self.prelude.push(Stmt::Assign(py.clone(), init));
            return Ok(name(&py));
        }
        if CODE_GLOBALS.contains(&n) {
            return Ok(Py::Index(Box::new(name("O.GLOBALS")), Box::new(py::s(n))));
        }
        if n.starts_with('$') {
            return Err(format!("n8n variable '{n}' is not supported"));
        }
        if UNSUPPORTED_GLOBALS.contains(&n) {
            return Err(format!("'{n}' is not supported in translated Code nodes"));
        }
        Ok(mcall("J", "ref_error", vec![py::s(n)]))
    }

    fn chain(&mut self, e: &E) -> R<Py> {
        enum Link {
            Member(String),
            Index(Py),
            Call(Py),
        }
        let mut links: Vec<(Link, bool)> = vec![];
        let mut cur = e;
        loop {
            match cur {
                E::Member(o, p, opt) => {
                    links.push((Link::Member(p.clone()), *opt));
                    cur = o;
                }
                E::Index(o, i, opt) => {
                    let ix = self.expr(i)?;
                    links.push((Link::Index(ix), *opt));
                    cur = o;
                }
                E::Call(f, a, opt) => {
                    let args = self.args(a)?;
                    links.push((Link::Call(args), *opt));
                    cur = f;
                }
                _ => break,
            }
        }
        links.reverse();
        let mut i = 0;
        let mut val = match (cur, links.first()) {
            (E::Ident(n), Some((Link::Call(args), false))) if n == "$" && self.lookup("$").is_none() => {
                i = 1;
                let Py::List(a) = args else { return Err("$() with spread arguments".into()) };
                if a.len() != 1 {
                    return Err("$() takes exactly one node name".into());
                }
                call(py::attr(name("c"), "dollar"), vec![a[0].clone()])
            }
            (E::Ident(n), Some((Link::Call(args), false))) if n == "$items" && self.lookup("$items").is_none() => {
                i = 1;
                let Py::List(a) = args else { return Err("$items() with spread arguments".into()) };
                call(py::attr(name("c"), "items_fn"), a.clone())
            }
            (E::Ident(n), Some((Link::Call(Py::List(a)), false))) if self.lookup(n).is_some() => {
                // Direct call of a local function.
                i = 1;
                let f = self.ident(n)?;
                call(f, a.clone())
            }
            _ => self.expr(cur)?,
        };
        let mut guards: Vec<(String, Py)> = vec![];
        while i < links.len() {
            let (link, optional) = &links[i];
            if *optional {
                let t = self.fresh("_t");
                guards.push((t.clone(), val));
                val = name(&t);
            }
            let next_call = match links.get(i + 1) {
                Some((Link::Call(a), opt)) => Some((a.clone(), *opt)),
                _ => None,
            };
            match (link, next_call) {
                (Link::Member(_) | Link::Index(_), Some((_, true))) => {
                    return Err("optional method call 'obj.m?.()' is not supported".into())
                }
                (Link::Member(p), Some((args, false))) => {
                    val = mcall("O", "call", vec![val, py::s(p), args]);
                    i += 2;
                    continue;
                }
                (Link::Index(k), Some((args, false))) => {
                    val = mcall("O", "call", vec![val, k.clone(), args]);
                    i += 2;
                    continue;
                }
                (Link::Member(p), None) => val = mcall("O", "get", vec![val, py::s(p)]),
                (Link::Index(k), None) => val = mcall("O", "get", vec![val, k.clone()]),
                (Link::Call(args), _) => val = mcall("O", "invoke", vec![val, args.clone()]),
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

    #[allow(clippy::nonminimal_bool)]
    fn unary(&mut self, op: &str, x: &E) -> R<Py> {
        Ok(match op {
            "!" => Py::Not(Box::new(self.test(x)?)),
            "-" => mcall("J", "neg", vec![self.expr(x)?]),
            "+" => mcall("J", "to_num", vec![self.expr(x)?]),
            "~" => mcall("J", "bitnot", vec![self.expr(x)?]),
            "typeof" => {
                if let E::Ident(n) = x {
                    if self.lookup(n).is_none()
                        && !n.starts_with('$')
                        && !CODE_GLOBALS.contains(&n.as_str())
                        && !(n == "items" && self.mode == Mode::AllItems)
                        && !(n == "item" && self.mode == Mode::EachItem)
                    {
                        return Ok(py::s("undefined"));
                    }
                }
                mcall("J", "typeof", vec![self.expr(x)?])
            }
            "void" => mcall("J", "void", vec![self.expr(x)?]),
            "delete" => match x {
                E::Member(..) | E::Index(..) => {
                    let (o, k) = self.member_parts(x)?;
                    mcall("O", "delete", vec![o, k])
                }
                _ => return Err("'delete' of a variable is not supported".into()),
            },
            other => return Err(format!("unary operator '{other}' is not supported")),
        })
    }

    fn update(&mut self, op: &str, prefix: bool, target: &E) -> R<Py> {
        let f = if op == "++" { "inc" } else { "dec" };
        match target {
            E::Ident(n) => {
                let py = self.write_target(n)?;
                if prefix {
                    Ok(Py::Walrus(py.clone(), Box::new(mcall("J", f, vec![name(&py)]))))
                } else {
                    let old = self.fresh("_old");
                    Ok(mcall(
                        "J",
                        "first",
                        vec![
                            Py::Walrus(old.clone(), Box::new(mcall("J", "to_num", vec![name(&py)]))),
                            Py::Walrus(py, Box::new(mcall("J", f, vec![name(&old)]))),
                        ],
                    ))
                }
            }
            _ => {
                let (obj, key) = self.member_parts(target)?;
                let (o, k) = (self.fresh("_o"), self.fresh("_k"));
                let get = mcall("O", "get", vec![Py::Walrus(o.clone(), Box::new(obj)), Py::Walrus(k.clone(), Box::new(key))]);
                if prefix {
                    let t = self.fresh("_v");
                    Ok(mcall(
                        "J",
                        "last",
                        vec![
                            Py::Walrus(t.clone(), Box::new(get)),
                            mcall("O", "set", vec![name(&o), name(&k), mcall("J", f, vec![name(&t)])]),
                        ],
                    ))
                } else {
                    let old = self.fresh("_old");
                    Ok(mcall(
                        "J",
                        "first",
                        vec![
                            Py::Walrus(old.clone(), Box::new(mcall("J", "to_num", vec![get]))),
                            mcall("O", "set", vec![name(&o), name(&k), mcall("J", f, vec![name(&old)])]),
                        ],
                    ))
                }
            }
        }
    }

    fn assign_expr(&mut self, op: &str, target: &Pat, value: &E) -> R<Py> {
        let logical = matches!(op, "&&=" | "||=" | "??=");
        match target {
            Pat::Ident(n) => {
                let py = self.write_target(n)?;
                let v = self.expr(value)?;
                if op == "=" {
                    return Ok(Py::Walrus(py, Box::new(v)));
                }
                if logical {
                    let assign = Py::Walrus(py.clone(), Box::new(v));
                    return Ok(Py::IfExp {
                        test: Box::new(logical_test(op, name(&py))),
                        body: Box::new(assign),
                        orelse: Box::new(name(&py)),
                    });
                }
                Ok(Py::Walrus(py.clone(), Box::new(mcall("J", compound_fn(op)?, vec![name(&py), v]))))
            }
            Pat::Expr(m) => {
                let (obj, key) = self.member_parts(m)?;
                if op == "=" {
                    let v = self.expr(value)?;
                    return Ok(mcall("O", "set", vec![obj, key, v]));
                }
                let (o, k) = (self.fresh("_o"), self.fresh("_k"));
                let cur = mcall("O", "get", vec![Py::Walrus(o.clone(), Box::new(obj)), Py::Walrus(k.clone(), Box::new(key))]);
                let v = self.expr(value)?;
                if logical {
                    let t = self.fresh("_v");
                    let set = mcall("O", "set", vec![name(&o), name(&k), v]);
                    return Ok(Py::IfExp {
                        test: Box::new(logical_test(op, Py::Walrus(t.clone(), Box::new(cur)))),
                        body: Box::new(set),
                        orelse: Box::new(name(&t)),
                    });
                }
                Ok(mcall("O", "set", vec![name(&o), name(&k), mcall("J", compound_fn(op)?, vec![cur, v])]))
            }
            _ => Err("destructuring assignment is only supported as a statement".into()),
        }
    }

    fn binary(&mut self, op: &str, l: &E, r: &E) -> R<Py> {
        match op {
            "&&" | "||" | "??" => {
                let t = self.fresh("_t");
                let lv = self.expr(l)?;
                let rv = self.expr(r)?;
                let w = Py::Walrus(t.clone(), Box::new(lv));
                return Ok(match op {
                    "&&" => Py::IfExp { test: Box::new(mcall("J", "truthy", vec![w])), body: Box::new(rv), orelse: Box::new(name(&t)) },
                    "||" => Py::IfExp { test: Box::new(mcall("J", "truthy", vec![w])), body: Box::new(name(&t)), orelse: Box::new(rv) },
                    _ => Py::IfExp { test: Box::new(mcall("J", "nullish_p", vec![w])), body: Box::new(rv), orelse: Box::new(name(&t)) },
                });
            }
            "!==" => return Ok(Py::Not(Box::new(mcall("J", "strict_eq", vec![self.expr(l)?, self.expr(r)?])))),
            "!=" => return Ok(Py::Not(Box::new(mcall("J", "loose_eq", vec![self.expr(l)?, self.expr(r)?])))),
            "in" => return Ok(mcall("O", "has_in", vec![self.expr(l)?, self.expr(r)?])),
            "instanceof" => return Ok(mcall("O", "instanceof", vec![self.expr(l)?, self.expr(r)?])),
            _ => {}
        }
        let f = binop_fn(op)?;
        Ok(mcall("J", f, vec![self.expr(l)?, self.expr(r)?]))
    }
}

fn binop_fn(op: &str) -> R<&'static str> {
    Ok(match op {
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
        "&" => "bitand",
        "|" => "bitor",
        "^" => "bitxor",
        "<<" => "shl",
        ">>" => "shr",
        ">>>" => "ushr",
        other => return Err(format!("operator '{other}' is not supported")),
    })
}

fn compound_fn(op: &str) -> R<&'static str> {
    binop_fn(op.strip_suffix('=').ok_or("bad compound operator")?)
}

fn logical_test(op: &str, cur: Py) -> Py {
    match op {
        "&&=" => mcall("J", "truthy", vec![cur]),
        "||=" => Py::Not(Box::new(mcall("J", "truthy", vec![cur]))),
        _ => mcall("J", "nullish_p", vec![cur]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(src: &str) -> String {
        let t = translate(src, Mode::AllItems).unwrap_or_else(|e| panic!("{src}: {e}"));
        py::module(&t.module)
    }

    #[test]
    fn closures_assign_outer_with_nonlocal() {
        let s = tr("let total = 0\nitems.forEach(i => { total += i.json.n })\nreturn [{json: {total}}]");
        assert!(s.contains("nonlocal v_total"), "{s}");
        assert!(s.contains("v_items = c.items_fn()"), "{s}");
    }

    #[test]
    fn shadowing_gets_unique_names() {
        let s = tr("let x = 1\n{ let x = 2; x++ }\nreturn x");
        assert!(s.contains("v_x = 1") && s.contains("v_x_2 = 2") && s.contains("return v_x\n"), "{s}");
    }

    #[test]
    fn loop_closures_capture_per_iteration_const() {
        let s = tr("const fs = []\nfor (const x of [1,2]) { fs.push(() => x) }\nreturn fs.map(f => f())");
        assert!(s.contains("v_x=v_x"), "{s}");
    }

    #[test]
    fn for_with_continue_runs_update() {
        let s = tr("let n = 0\nfor (let i = 0; i < 5; i++) { if (i % 2) continue; n += i }\nreturn n");
        assert!(s.contains("_cont"), "{s}");
    }

    #[test]
    fn unsupported_constructs_are_reported() {
        for (src, want) in [
            ("return this.helpers", "'this'"),
            ("const x = require('x')", "require"),
            ("class A {}", "class"),
            ("a: for(;;) { break a }", "label"),
            ("const a = 1; a = 2", "constant"),
            ("return $getWorkflowStaticData('global')", "$getWorkflowStaticData"),
            ("function* g() {}", "generator"),
        ] {
            let e = translate(src, Mode::AllItems).err().unwrap_or_default();
            assert!(e.contains(want), "{src} → {e}");
        }
    }
}
