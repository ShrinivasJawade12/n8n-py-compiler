//! The whole compiler pipeline: n8n JSON → IR → analysis → optimization → Python project
//! → validation → migration report. Used by the CLI and (later) the UI server.

use crate::analysis;
use crate::backend::{self, BackendOptions, Generated, NodeStatus};
use crate::ir::{self, IrWorkflow};
use crate::optimize::{self, OptOptions};
use crate::validate::{self, Check, CheckStatus};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct CompileOptions {
    pub opt: OptOptions,
    pub backend: BackendOptions,
    pub validate: bool,
    /// Maximum repair attempts after a failed validation (0 disables the repair loop).
    pub max_repairs: usize,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MigrationStatus {
    /// Every node converted and every validation check passed.
    Success,
    /// Generated, but some nodes are stubs or have untranslated values.
    Partial,
    /// Generated, but some checks could not run; behaviour not confirmed.
    Unverified,
    /// A validation check failed.
    Failed,
    /// Unsupported nodes and stubs not allowed: no project generated.
    Blocked,
}

pub struct Outcome {
    pub ir: IrWorkflow,
    pub generated: Generated,
    pub status: MigrationStatus,
    pub report: Value,
}

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("cannot parse workflow: {0}")]
    Parse(String),
    #[error("internal error: generated IR is invalid: {0}")]
    InvalidIr(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Compile to IR and generate the project files (in memory).
/// Progress callback: `(stage, message)`. Stages: parse, ir, optimize, analysis, codegen,
/// write, security, validate, repair, done.
pub type Progress<'a> = &'a (dyn Fn(&str, &str) + Sync);

fn silent(_: &str, _: &str) {}

pub fn compile(src: &str, opts: &CompileOptions) -> Result<(IrWorkflow, Generated, Vec<optimize::PassRecord>, Vec<Value>), PipelineError> {
    compile_with(src, opts, &silent)
}

pub fn compile_with(
    src: &str,
    opts: &CompileOptions,
    p: Progress,
) -> Result<(IrWorkflow, Generated, Vec<optimize::PassRecord>, Vec<Value>), PipelineError> {
    p("parse", "parsing the workflow and its expressions; building the IR");
    let (mut ir, violations) = ir::compile_to_ir(src).map_err(|e| PipelineError::Parse(e.to_string()))?;
    if !violations.is_empty() {
        return Err(PipelineError::InvalidIr(format!("{violations:?}")));
    }
    p("ir", &format!("IR {} valid: {} nodes, {} edges", ir.ir_version, ir.nodes.len(), ir.edges.len()));
    p("optimize", if opts.opt.enabled { "running optimization passes" } else { "optimizations disabled" });
    let passes = optimize::optimize(&mut ir, &opts.opt);
    p("analysis", "control-flow, data-flow, type and dependency analysis");
    let analysis = analysis::run(&ir);
    let diags: Vec<Value> = ir
        .diagnostics
        .iter()
        .map(|d| serde_json::to_value(d).unwrap_or_default())
        .chain(analysis.diagnostics().iter().map(|d| serde_json::to_value(d).unwrap_or_default()))
        .collect();
    p("codegen", "generating the Python project");
    let generated = backend::generate(&ir, &opts.backend);
    p("codegen", &format!("{} files, {} node(s) blocked", generated.files.len(), generated.blocking().len()));
    Ok((ir, generated, passes, diags))
}

/// Full pipeline writing to `out`. `out` must not exist, be empty, or be a previous n8n2py output.
pub fn compile_to_dir(src: &str, out: &Path, opts: &CompileOptions) -> Result<Outcome, PipelineError> {
    compile_to_dir_with(src, out, opts, &silent)
}

pub fn compile_to_dir_with(src: &str, out: &Path, opts: &CompileOptions, p: Progress) -> Result<Outcome, PipelineError> {
    let mut opts = opts.clone();
    let mut history: Vec<crate::repair::Attempt> = vec![];
    loop {
        let (ir, generated, passes, diags, checks, blocked) = build_once(src, out, &opts, p)?;
        let status = status_of(&generated, &checks, blocked, opts.validate, error_count(&diags));
        if let Some(last) = history.last_mut() {
            last.resolved = Some(status != MigrationStatus::Failed);
        }
        let retry = if status == MigrationStatus::Failed && history.len() < opts.max_repairs {
            crate::repair::next(&checks, &generated, &opts, &history)
        } else {
            None
        };
        if let Some((next_opts, attempt)) = retry {
            p("repair", &format!("attempt {}: {} ({})", attempt.attempt, attempt.rule, attempt.change));
            history.push(attempt);
            opts = next_opts;
            // Everything in `out` was written by the attempt just made (prepare_dir checked it).
            std::fs::remove_dir_all(out)?;
            continue;
        }
        let mut report = report(&ir, &generated, &passes, &diags, &checks, status, &opts, source_node_count(src));
        report["correction_history"] = serde_json::to_value(&history).unwrap_or_default();
        std::fs::write(out.join("migration_report.json"), serde_json::to_string_pretty(&report).unwrap_or_default() + "\n")?;
        p("done", &serde_json::to_value(status).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default());
        return Ok(Outcome { ir, generated, status, report });
    }
}

type Built = (IrWorkflow, Generated, Vec<optimize::PassRecord>, Vec<Value>, Vec<Check>, bool);

fn build_once(src: &str, out: &Path, opts: &CompileOptions, p: Progress) -> Result<Built, PipelineError> {
    let (ir, generated, passes, diags) = compile_with(src, opts, p)?;
    prepare_dir(out)?;
    let blocked = !generated.blocking().is_empty();
    let mut checks: Vec<Check> = vec![];
    if blocked {
        p("codegen", "unsupported nodes: no project generated (allow stubs to generate one)");
    } else {
        p("write", &format!("writing {} files", generated.files.len()));
        for (rel, content) in &generated.files {
            let p = out.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&p, content)?;
        }
        p("security", "scanning generated files for credentials");
        checks.push(validate::secrets::scan(src, &generated.files));
        if opts.validate {
            validate::format(out);
            let pkgs: Vec<&str> = generated.packages.iter().copied().collect();
            checks.extend(validate::validate_with(out, &pkgs, p));
        }
    }
    Ok((ir, generated, passes, diags, checks, blocked))
}

fn prepare_dir(out: &Path) -> Result<(), PipelineError> {
    if out.exists() {
        let empty = std::fs::read_dir(out)?.next().is_none();
        if !empty {
            let ours = out.join("migration_report.json").exists() && out.join("workflow").exists()
                || std::fs::read_dir(out)?.count() == 1 && out.join("migration_report.json").exists();
            if !ours {
                return Err(PipelineError::Io(std::io::Error::other(format!(
                    "output directory {} is not empty and is not a previous n8n2py output; refusing to overwrite",
                    out.display()
                ))));
            }
            std::fs::remove_dir_all(out)?;
        }
    }
    std::fs::create_dir_all(out)?;
    Ok(())
}

/// Number of error-severity diagnostics (e.g. connections to unknown nodes).
pub fn error_count(diags: &[Value]) -> usize {
    diags.iter().filter(|d| d.get("severity").and_then(|s| s.as_str()) == Some("error")).count()
}

/// Executable nodes in the source export (sticky notes are annotations, not nodes).
pub fn source_node_count(src: &str) -> usize {
    let v: Value = serde_json::from_str(src).unwrap_or_default();
    let v = if v.is_array() { v.get(0).cloned().unwrap_or_default() } else { v };
    let root = if v.get("nodes").is_none() { v.get("data").cloned().unwrap_or_default() } else { v };
    root.get("nodes")
        .and_then(|n| n.as_array())
        .map_or(0, |a| a.iter().filter(|n| n.get("type").and_then(|t| t.as_str()) != Some("n8n-nodes-base.stickyNote")).count())
}

fn status_of(g: &Generated, checks: &[Check], blocked: bool, validated: bool, errors: usize) -> MigrationStatus {
    if blocked {
        return MigrationStatus::Blocked;
    }
    if checks.iter().any(|c| c.status == CheckStatus::Failed) {
        return MigrationStatus::Failed;
    }
    // Error diagnostics mean the source workflow itself is inconsistent (dangling connections,
    // unknown node references): the code may be correct for what n8n would run, but the
    // migration cannot be called complete.
    if errors > 0 || g.nodes.iter().any(|n| matches!(n.status, NodeStatus::Stub | NodeStatus::Partial)) {
        return MigrationStatus::Partial;
    }
    if !validated || checks.iter().any(|c| c.status == CheckStatus::Unverified) || g.nodes.iter().any(|n| !n.differences.is_empty()) {
        return MigrationStatus::Unverified;
    }
    MigrationStatus::Success
}

#[allow(clippy::too_many_arguments)]
fn report(
    ir: &IrWorkflow,
    g: &Generated,
    passes: &[optimize::PassRecord],
    diags: &[Value],
    checks: &[Check],
    status: MigrationStatus,
    opts: &CompileOptions,
    src_nodes: usize,
) -> Value {
    let count = |s: NodeStatus| g.nodes.iter().filter(|n| n.status == s).count();
    let mut not_verified = vec![
        "Behavioural equivalence with a real n8n execution was not tested (equivalence testing is Phase 7).".to_string(),
        "Generated tests mock HTTP responses and skip waits; real external services were not called.".to_string(),
    ];
    if !opts.validate {
        not_verified.push("Validation was disabled (--no-validate): the generated code was not parsed, imported or tested.".into());
    }
    let errors = error_count(diags);
    if errors > 0 {
        not_verified.push(format!(
            "The source workflow has {errors} error diagnostic(s) (see 'diagnostics'); nodes cut off by them were not migrated."
        ));
    }
    if src_nodes > g.nodes.len() {
        not_verified.push(format!(
            "{} of {src_nodes} source nodes are not in the generated code (unreachable, disabled-and-elided, or optimized away; see 'optimizations').",
            src_nodes - g.nodes.len()
        ));
    }
    for n in &g.nodes {
        for d in &n.differences {
            not_verified.push(format!("{}: {d}", n.name));
        }
    }
    for c in checks.iter().filter(|c| c.status == CheckStatus::Unverified) {
        not_verified.push(format!("{}: {}", c.name, c.detail));
    }
    json!({
        "report_version": "1",
        "compiler": {"name": "n8n2py", "version": crate::VERSION, "ir_version": ir.ir_version},
        "workflow": {"name": ir.meta.name, "n8n_id": ir.meta.n8n_id, "source_hash": ir.meta.source_hash},
        "status": status,
        "summary": {
            "nodes": g.nodes.len(),
            "converted": count(NodeStatus::Converted),
            "partial": count(NodeStatus::Partial),
            "stub": count(NodeStatus::Stub),
            "unsupported": count(NodeStatus::Unsupported),
        },
        "nodes": g.nodes,
        "optimizations": {"enabled": opts.opt.enabled, "skipped": opts.opt.skip, "passes": passes},
        "diagnostics": diags,
        "configuration": {"environment_variables": g.env_keys, "python_packages": g.packages},
        "validation": checks,
        "not_verified": not_verified,
    })
}
