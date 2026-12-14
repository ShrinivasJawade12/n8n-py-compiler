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
pub fn compile(src: &str, opts: &CompileOptions) -> Result<(IrWorkflow, Generated, Vec<optimize::PassRecord>, Vec<Value>), PipelineError> {
    let (mut ir, violations) = ir::compile_to_ir(src).map_err(|e| PipelineError::Parse(e.to_string()))?;
    if !violations.is_empty() {
        return Err(PipelineError::InvalidIr(format!("{violations:?}")));
    }
    let passes = optimize::optimize(&mut ir, &opts.opt);
    let analysis = analysis::run(&ir);
    let diags: Vec<Value> = ir
        .diagnostics
        .iter()
        .map(|d| serde_json::to_value(d).unwrap_or_default())
        .chain(analysis.diagnostics().iter().map(|d| serde_json::to_value(d).unwrap_or_default()))
        .collect();
    let generated = backend::generate(&ir, &opts.backend);
    Ok((ir, generated, passes, diags))
}

/// Full pipeline writing to `out`. `out` must not exist, be empty, or be a previous n8n2py output.
pub fn compile_to_dir(src: &str, out: &Path, opts: &CompileOptions) -> Result<Outcome, PipelineError> {
    let (ir, generated, passes, diags) = compile(src, opts)?;
    prepare_dir(out)?;
    let blocked = !generated.blocking().is_empty();
    let mut checks: Vec<Check> = vec![];
    if !blocked {
        for (rel, content) in &generated.files {
            let p = out.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&p, content)?;
        }
        if opts.validate {
            validate::format(out);
            let pkgs: Vec<&str> = generated.packages.iter().copied().collect();
            checks = validate::validate(out, &pkgs);
        }
    }
    let status = status_of(&generated, &checks, blocked, opts.validate);
    let report = report(&ir, &generated, &passes, &diags, &checks, status, opts);
    std::fs::write(out.join("migration_report.json"), serde_json::to_string_pretty(&report).unwrap_or_default() + "\n")?;
    Ok(Outcome { ir, generated, status, report })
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

fn status_of(g: &Generated, checks: &[Check], blocked: bool, validated: bool) -> MigrationStatus {
    if blocked {
        return MigrationStatus::Blocked;
    }
    if checks.iter().any(|c| c.status == CheckStatus::Failed) {
        return MigrationStatus::Failed;
    }
    if g.nodes.iter().any(|n| matches!(n.status, NodeStatus::Stub | NodeStatus::Partial)) {
        return MigrationStatus::Partial;
    }
    if !validated || checks.iter().any(|c| c.status == CheckStatus::Unverified) {
        return MigrationStatus::Unverified;
    }
    MigrationStatus::Success
}

fn report(
    ir: &IrWorkflow,
    g: &Generated,
    passes: &[optimize::PassRecord],
    diags: &[Value],
    checks: &[Check],
    status: MigrationStatus,
    opts: &CompileOptions,
) -> Value {
    let count = |s: NodeStatus| g.nodes.iter().filter(|n| n.status == s).count();
    let mut not_verified = vec![
        "Behavioural equivalence with a real n8n execution was not tested (equivalence testing is Phase 7).".to_string(),
        "Generated tests mock HTTP responses and skip waits; real external services were not called.".to_string(),
    ];
    if !opts.validate {
        not_verified.push("Validation was disabled (--no-validate): the generated code was not parsed, imported or tested.".into());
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
