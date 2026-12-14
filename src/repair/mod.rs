//! Rule-based repair loop (no AI): when validation fails, localise the failure, apply the
//! first matching deterministic strategy, recompile, re-validate; stop after `max_repairs`.
//!
//! Strategies, in order:
//! 1. `disable_optimizations` – a failing check while optimizations were on: recompile with
//!    `--no-opt` (an optimization pass may have changed behaviour). The attempt records
//!    whether that removed the failure, so the pass can be investigated.
//! 2. `stub_failing_nodes` – the failure output names specific generated node modules and
//!    stubs are allowed (`--allow-stubs`): those nodes become explicit stubs, so the result is
//!    honestly *partial* instead of silently wrong. Never applied without `--allow-stubs`.
//!
//! A leaked secret is never "repaired": it is a compiler bug and stays a failure.
//! Every attempt is recorded in the report's `correction_history`.

use crate::backend::Generated;
use crate::pipeline::CompileOptions;
use crate::validate::{Check, CheckStatus};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Attempt {
    pub attempt: usize,
    pub rule: String,
    pub trigger: String,
    pub change: String,
    /// Filled in after re-validation: whether the failure went away.
    pub resolved: Option<bool>,
}

fn failed(checks: &[Check]) -> Vec<&Check> {
    checks.iter().filter(|c| c.status == CheckStatus::Failed).collect()
}

/// Nodes named in failure output: a traceback through `workflow/nodes/<module>.py`, or the
/// engine's `node '<name>' failed: ...` error.
pub fn localise(checks: &[Check], g: &Generated) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for c in failed(checks) {
        let text = c.detail.replace('\\', "/");
        for n in &g.nodes {
            let in_module = text.contains(&format!("workflow/nodes/{}.py", n.module));
            let reported = text.contains(&format!("node '{}' failed", n.name));
            if (in_module || reported) && !out.iter().any(|(id, _)| id == &n.id) {
                let line = text.lines().rev().find(|l| !l.trim().is_empty() && !l.starts_with(' ')).unwrap_or("").trim().to_string();
                out.push((n.id.clone(), format!("{} check failed in this node: {line}", c.name)));
            }
        }
    }
    out
}

/// Next strategy to try, or `None` when no rule applies (the failure is reported as is).
pub fn next(checks: &[Check], g: &Generated, opts: &CompileOptions, history: &[Attempt]) -> Option<(CompileOptions, Attempt)> {
    let fails = failed(checks);
    if fails.is_empty() || fails.iter().any(|c| c.name == "no_secrets") {
        return None;
    }
    let what = fails.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
    let n = history.len() + 1;
    let tried = |r: &str| history.iter().any(|a| a.rule == r);
    if opts.opt.enabled && !tried("disable_optimizations") {
        let mut o = opts.clone();
        o.opt.enabled = false;
        let attempt = Attempt {
            attempt: n,
            rule: "disable_optimizations".into(),
            trigger: format!("failed: {what}"),
            change: "recompiled with optimizations disabled".into(),
            resolved: None,
        };
        return Some((o, attempt));
    }
    if opts.backend.allow_stubs {
        let new: Vec<(String, String)> =
            localise(checks, g).into_iter().filter(|(id, _)| !opts.backend.force_stub.contains_key(id)).collect();
        if !new.is_empty() {
            let mut o = opts.clone();
            let ids: Vec<String> = new.iter().map(|(id, _)| id.clone()).collect();
            o.backend.force_stub.extend(new);
            let attempt = Attempt {
                attempt: n,
                rule: "stub_failing_nodes".into(),
                trigger: format!("failed: {what}"),
                change: format!("replaced node(s) {} with explicit stubs", ids.join(", ")),
                resolved: None,
            };
            return Some((o, attempt));
        }
    }
    None
}
