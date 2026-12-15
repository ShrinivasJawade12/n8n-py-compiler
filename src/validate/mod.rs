//! Validation of a generated project: Python syntax, imports, lint, and its generated tests.
//!
//! Generated code is executed only inside a [`sandbox::Sandbox`]: a temporary working copy,
//! scrubbed environment, in-process network/process guard, OS resource limits (Windows Job
//! Object) and a wall-clock limit.

pub mod branches;
pub mod sandbox;
pub mod secrets;

use serde::Serialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Passed,
    Failed,
    /// Could not be run here (missing tool or package); the result is unknown.
    Unverified,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: String,
    pub status: CheckStatus,
    pub detail: String,
}

pub(crate) fn check(name: &str, status: CheckStatus, detail: impl Into<String>) -> Check {
    Check { name: name.into(), status, detail: detail.into() }
}

pub use sandbox::{run, Output};

fn command(program: &str, dir: &Path) -> Command {
    sandbox::base_command(program, dir)
}

/// The Python interpreter to use: `N8N2PY_PYTHON`, else `python`, else `python3`.
pub fn find_python() -> Option<(String, String)> {
    let mut candidates = vec![];
    if let Ok(p) = std::env::var("N8N2PY_PYTHON") {
        candidates.push(p);
    }
    candidates.extend(["python".to_string(), "python3".to_string()]);
    for p in candidates {
        let mut c = command(&p, Path::new("."));
        c.args(["-c", "import sys; print('%d.%d.%d' % sys.version_info[:3])"]);
        if let Ok(o) = run(c, Duration::from_secs(20)) {
            let v = o.text.trim().to_string();
            if o.ok && v.split('.').next() == Some("3") && v.split('.').nth(1).and_then(|m| m.parse::<u32>().ok()).unwrap_or(0) >= 10 {
                return Some((p, v));
            }
        }
    }
    None
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

const SYNTAX_CHECK: &str = "import ast, pathlib, sys\nbad = []\nfor p in sorted(pathlib.Path('.').rglob('*.py')):\n    try:\n        ast.parse(p.read_text(encoding='utf-8'), str(p))\n    except SyntaxError as e:\n        bad.append(f'{p}:{e.lineno}: {e.msg}')\nprint('\\n'.join(bad))\nsys.exit(1 if bad else 0)\n";

/// Import module names for pip packages.
fn import_name(pkg: &str) -> &str {
    match pkg {
        "beautifulsoup4" => "bs4",
        "charset-normalizer" => "charset_normalizer",
        p => p,
    }
}

pub fn validate(dir: &Path, packages: &[&str]) -> Vec<Check> {
    validate_with(dir, packages, &|_, _| {})
}

pub fn validate_with(dir: &Path, packages: &[&str], p: crate::pipeline::Progress) -> Vec<Check> {
    let mut out = vec![];
    p("validate", "creating the sandbox");
    let Some((py, version)) = find_python() else {
        let why = "no Python ≥ 3.10 found (set N8N2PY_PYTHON); generated code was not executed";
        for n in ["python_syntax", "imports", "tests"] {
            out.push(check(n, CheckStatus::Unverified, why));
        }
        return out;
    };
    let limit = Duration::from_secs(300);
    let sb = match sandbox::Sandbox::new(dir) {
        Ok(s) => s,
        Err(e) => {
            for n in ["python_syntax", "imports", "tests"] {
                out.push(check(n, CheckStatus::Unverified, format!("could not create the validation sandbox: {e}")));
            }
            return out;
        }
    };
    let mut limited = false;
    p("validate", "checking Python syntax");
    // 1. Syntax of every generated file (parsed, never executed).
    let mut c = sb.python(&py);
    c.args(["-c", SYNTAX_CHECK]);
    match run(c, limit) {
        Ok(o) if o.ok => out.push(check("python_syntax", CheckStatus::Passed, format!("all files parse (Python {version})"))),
        Ok(o) => out.push(check("python_syntax", CheckStatus::Failed, tail(&o.text, 20))),
        Err(e) => out.push(check("python_syntax", CheckStatus::Unverified, e.to_string())),
    }
    // 2. Third-party packages present in this interpreter?
    let mut missing = vec![];
    for p in packages.iter().chain(["pytest"].iter()) {
        let mut c = sb.python(&py);
        c.args(["-c", &format!("import {}", import_name(p))]);
        if !run(c, Duration::from_secs(60)).map(|o| o.ok).unwrap_or(false) {
            missing.push(*p);
        }
    }
    p("validate", "linting (undefined names, invalid code)");
    // 3. Lint for definite errors (undefined names, syntax-level issues) when ruff exists.
    let mut c = sb.tool("ruff");
    c.args(["check", "--quiet", "--no-cache", "--select", "F821,F822,F823,E9,F63,F7", "."]);
    match run(c, Duration::from_secs(120)) {
        Ok(o) if o.ok => out.push(check("lint", CheckStatus::Passed, "ruff: no undefined names or invalid code")),
        Ok(o) if o.text.contains("not recognized") || o.text.is_empty() && !o.ok => {
            out.push(check("lint", CheckStatus::Unverified, "ruff not available"))
        }
        Ok(o) => out.push(check("lint", CheckStatus::Failed, tail(&o.text, 30))),
        Err(_) => out.push(check("lint", CheckStatus::Unverified, "ruff not available")),
    }
    let missing_runtime: Vec<&str> = missing.iter().copied().filter(|p| *p != "pytest").collect();
    p("validate", "importing the generated project");
    // 4. Import the whole workflow (all node modules and the runtime).
    if !missing_runtime.is_empty() {
        out.push(check("imports", CheckStatus::Unverified, format!("packages not installed for {py}: {}", missing_runtime.join(", "))));
    } else {
        let mut c = sb.python(&py);
        c.args(["-c", "import main, workflow.graph"]);
        match run(c, limit) {
            Ok(o) if o.ok && !o.text.contains("n8n2py sandbox:") => {
                out.push(check("imports", CheckStatus::Passed, "main and workflow.graph import cleanly"))
            }
            Ok(o) => out.push(check("imports", CheckStatus::Failed, tail(&o.text, 20))),
            Err(e) => out.push(check("imports", CheckStatus::Unverified, e.to_string())),
        }
    }
    p("validate", "running generated tests in the sandbox");
    // 5. Generated tests.
    if !missing.is_empty() {
        out.push(check("tests", CheckStatus::Unverified, format!("packages not installed for {py}: {}", missing.join(", "))));
    } else {
        let mut c = sb.python(&py);
        c.args(["-m", "pytest", "-q", "-rxXs", "--no-header", "-p", "no:cacheprovider"]);
        let r = run(c, limit);
        limited = r.as_ref().is_ok_and(|o| o.limited);
        match r {
            Ok(o) if o.timed_out => out.push(check("tests", CheckStatus::Failed, "timed out after 300 s")),
            Ok(o) if o.ok && o.text.contains(" skipped") => out.push(check("tests", CheckStatus::Unverified, tail(&o.text, 12))),
            Ok(o) if o.ok => out.push(check("tests", CheckStatus::Passed, tail(&o.text, 8))),
            Ok(o) => out.push(check("tests", CheckStatus::Failed, tail(&o.text, 40))),
            Err(e) => out.push(check("tests", CheckStatus::Unverified, e.to_string())),
        }
    }
    out.push(check(
        "sandbox",
        CheckStatus::Passed,
        format!(
            "generated code ran in a temporary copy with network, DNS and process creation blocked{}",
            if limited {
                "; OS limits: 1 GiB memory per process, 4 processes (Windows Job Object)"
            } else {
                "; OS resource limits not applied on this host"
            }
        ),
    ));
    out
}

/// Format generated code with `ruff format` when available (readability only).
pub fn format(dir: &Path) -> bool {
    let mut c = command("ruff", dir);
    c.args(["format", "--quiet", "--no-cache", "--line-length", "110", "."]);
    run(c, Duration::from_secs(120)).map(|o| o.ok).unwrap_or(false)
}
