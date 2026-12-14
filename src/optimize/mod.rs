//! Optimization pass manager. Every pass must preserve observable workflow behaviour;
//! after each pass the IR is re-validated and the pass is rolled back if it broke anything.
pub mod consteval;
pub mod passes;
pub mod util;

use crate::ir::{validator::validate, IrWorkflow};
use serde::Serialize;
use std::collections::BTreeSet;

type Pass = fn(&mut IrWorkflow) -> Vec<String>;

/// Graph and expression passes, iterated to a fixpoint; helper extraction runs last.
pub const PASSES: &[(&str, Pass)] = &[
    ("expr_simplify", passes::expr_simplify),
    ("const_fold", passes::const_fold),
    ("const_branch", passes::const_branch),
    ("redundant_ops", passes::redundant_ops),
    ("disabled_elision", passes::disabled_elision),
    ("noop_elision", passes::noop_elision),
    ("dead_nodes", passes::dead_nodes),
];
/// Annotation passes run once at the end; `prune_dependencies` always runs (even with
/// optimizations disabled) because code generation relies on `requirements`.
pub const FINAL_PASSES: &[(&str, Pass)] =
    &[("extract_helpers", passes::extract_helpers), ("prune_dependencies", passes::prune_dependencies)];

#[derive(Debug, Clone, Default)]
pub struct OptOptions {
    pub enabled: bool,
    pub skip: BTreeSet<String>,
}

impl OptOptions {
    pub fn on() -> Self {
        Self { enabled: true, skip: BTreeSet::new() }
    }
    pub fn off() -> Self {
        Self { enabled: false, skip: BTreeSet::new() }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PassRecord {
    pub pass: String,
    pub round: usize,
    pub changes: Vec<String>,
    /// Set when the pass produced invalid IR and was undone.
    pub rolled_back: Option<String>,
}

const MAX_ROUNDS: usize = 4;

pub fn optimize(ir: &mut IrWorkflow, opts: &OptOptions) -> Vec<PassRecord> {
    let mut log = Vec::new();
    if !opts.enabled {
        // Requirements are still computed so the backend knows what to generate.
        passes::prune_dependencies(ir);
        return log;
    }
    let run = |ir: &mut IrWorkflow, name: &str, p: Pass, round: usize, log: &mut Vec<PassRecord>| -> bool {
        if opts.skip.contains(name) {
            return false;
        }
        let snapshot = ir.clone();
        let changes = p(ir);
        if changes.is_empty() {
            return false;
        }
        let v = validate(ir);
        if !v.is_empty() {
            *ir = snapshot;
            log.push(PassRecord { pass: name.into(), round, changes, rolled_back: Some(format!("{v:?}")) });
            return false;
        }
        log.push(PassRecord { pass: name.into(), round, changes, rolled_back: None });
        if !ir.optimizations.iter().any(|o| o == name) {
            ir.optimizations.push(name.into());
        }
        true
    };
    for round in 1..=MAX_ROUNDS {
        let mut changed = false;
        for (name, p) in PASSES {
            changed |= run(ir, name, *p, round, &mut log);
        }
        if !changed {
            break;
        }
    }
    for (name, p) in FINAL_PASSES {
        run(ir, name, *p, 0, &mut log);
    }
    log
}
