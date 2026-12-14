//! AST for Code-node JavaScript. Kept separate from the `{{ }}` expression AST, which is part
//! of the IR: Code-node source stays a constant string in the IR and is translated only by the
//! backend.

use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum E {
    Num(f64),
    Str(String),
    Tpl(Vec<TplPart>),
    Regex {
        pattern: String,
        flags: String,
    },
    Bool(bool),
    Null,
    Undef,
    Ident(String),
    This,
    Array(Vec<E>),
    Object(Vec<Prop>),
    Spread(Box<E>),
    Member(Box<E>, String, bool),
    Index(Box<E>, Box<E>, bool),
    Call(Box<E>, Vec<E>, bool),
    New(Box<E>, Vec<E>),
    Unary(&'static str, Box<E>),
    /// `++` / `--`; `prefix` tells `++x` from `x++`.
    Update {
        op: &'static str,
        prefix: bool,
        target: Box<E>,
    },
    Binary(&'static str, Box<E>, Box<E>),
    Assign {
        op: &'static str,
        target: Box<Pat>,
        value: Box<E>,
    },
    Cond(Box<E>, Box<E>, Box<E>),
    Seq(Vec<E>),
    Func(Rc<Func>),
    Await(Box<E>),
    /// `{ a = 1 }` shorthand initializer: only valid inside a destructuring pattern.
    CoverInit(String, Box<E>),
    TaggedTpl,
    Class,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TplPart {
    Str(String),
    Expr(E),
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropKey {
    Name(String),
    Computed(E),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Prop {
    KV(PropKey, E),
    Spread(E),
    /// Getter/setter: outside the supported subset.
    Accessor,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pat {
    Ident(String),
    /// Member/index target of an assignment.
    Expr(E),
    Obj {
        props: Vec<(PropKey, Pat, Option<E>)>,
        rest: Option<Box<Pat>>,
    },
    Arr {
        items: Vec<Option<(Pat, Option<E>)>>,
        rest: Option<Box<Pat>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub pat: Pat,
    pub default: Option<E>,
    pub rest: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Expr(E),
    Block(Vec<S>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Func {
    pub name: Option<String>,
    pub params: Vec<Param>,
    pub body: Body,
    pub arrow: bool,
    pub is_async: bool,
    pub generator: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Var,
    Let,
    Const,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ForInit {
    Var(Kind, Vec<(Pat, Option<E>)>),
    Expr(E),
}

#[derive(Debug, Clone, PartialEq)]
pub enum S {
    Var(Kind, Vec<(Pat, Option<E>)>),
    Expr(E),
    If(E, Box<S>, Option<Box<S>>),
    Block(Vec<S>),
    For {
        init: Option<ForInit>,
        test: Option<E>,
        update: Option<E>,
        body: Box<S>,
    },
    /// `for (kind pat of/in iter)`; `kind` is None for an existing binding / member target.
    ForOf {
        kind: Option<Kind>,
        pat: Pat,
        iter: E,
        body: Box<S>,
        is_in: bool,
    },
    While(E, Box<S>),
    DoWhile(Box<S>, E),
    Return(Option<E>),
    Break(Option<String>),
    Continue(Option<String>),
    Throw(E),
    Try {
        block: Vec<S>,
        param: Option<Pat>,
        handler: Option<Vec<S>>,
        finalizer: Option<Vec<S>>,
    },
    Func(Rc<Func>),
    Switch(E, Vec<(Option<E>, Vec<S>)>),
    Labeled(String, Box<S>),
    Empty,
    Class,
}
