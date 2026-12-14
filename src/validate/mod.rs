//! Validation of a generated project: Python syntax, imports, lint, and its generated tests.
//!
//! Generated code is executed only in a child process with a scrubbed environment (no
//! secrets or PYTHON* variables inherited), a time limit, and tests that block non-loopback
//! network access. Full sandboxing (resource limits, OS isolation) is Phase 7.

use serde::Serialize;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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

fn check(name: &str, status: CheckStatus, detail: impl Into<String>) -> Check {
    Check { name: name.into(), status, detail: detail.into() }
}

/// Environment variables passed through to child processes (everything else is dropped).
const KEEP_ENV: &[&str] =
    &["PATH", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "PATHEXT", "COMSPEC"];

fn command(program: &str, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for k in KEEP_ENV {
        if let Ok(v) = std::env::var(k) {
            c.env(k, v);
        }
    }
    c.env("PYTHONDONTWRITEBYTECODE", "1").env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8");
    c
}

pub struct Output {
    pub ok: bool,
    pub timed_out: bool,
    pub text: String,
}

/// Run with a time limit; the child is killed when it expires.
pub fn run(mut cmd: Command, limit: Duration) -> std::io::Result<Output> {
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = std::io::Read::read_to_string(o, &mut s);
        }
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = std::io::Read::read_to_string(e, &mut s);
        }
        s
    });
    let (ok, timed_out) = loop {
        if let Some(st) = child.try_wait()? {
            break (st.success(), false);
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break (false, true);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = format!("{}{}", out_t.join().unwrap_or_default(), err_t.join().unwrap_or_default());
    Ok(Output { ok, timed_out, text })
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
    pkg
}

pub fn validate(dir: &Path, packages: &[&str]) -> Vec<Check> {
    let mut out = vec![];
    let Some((py, version)) = find_python() else {
        let why = "no Python ≥ 3.10 found (set N8N2PY_PYTHON); generated code was not executed";
        for n in ["python_syntax", "imports", "tests"] {
            out.push(check(n, CheckStatus::Unverified, why));
        }
        return out;
    };
    let limit = Duration::from_secs(300);
    // 1. Syntax of every generated file (parsed, never executed).
    let mut c = command(&py, dir);
    c.args(["-c", SYNTAX_CHECK]);
    match run(c, limit) {
        Ok(o) if o.ok => out.push(check("python_syntax", CheckStatus::Passed, format!("all files parse (Python {version})"))),
        Ok(o) => out.push(check("python_syntax", CheckStatus::Failed, tail(&o.text, 20))),
        Err(e) => out.push(check("python_syntax", CheckStatus::Unverified, e.to_string())),
    }
    // 2. Third-party packages present in this interpreter?
    let mut missing = vec![];
    for p in packages.iter().chain(["pytest"].iter()) {
        let mut c = command(&py, dir);
        c.args(["-c", &format!("import {}", import_name(p))]);
        if !run(c, Duration::from_secs(60)).map(|o| o.ok).unwrap_or(false) {
            missing.push(*p);
        }
    }
    // 3. Lint for definite errors (undefined names, syntax-level issues) when ruff exists.
    let mut c = command("ruff", dir);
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
    // 4. Import the whole workflow (all node modules and the runtime).
    if !missing_runtime.is_empty() {
        out.push(check("imports", CheckStatus::Unverified, format!("packages not installed for {py}: {}", missing_runtime.join(", "))));
    } else {
        let mut c = command(&py, dir);
        c.args(["-c", "import main, workflow.graph"]);
        match run(c, limit) {
            Ok(o) if o.ok => out.push(check("imports", CheckStatus::Passed, "main and workflow.graph import cleanly")),
            Ok(o) => out.push(check("imports", CheckStatus::Failed, tail(&o.text, 20))),
            Err(e) => out.push(check("imports", CheckStatus::Unverified, e.to_string())),
        }
    }
    // 5. Generated tests.
    if !missing.is_empty() {
        out.push(check("tests", CheckStatus::Unverified, format!("packages not installed for {py}: {}", missing.join(", "))));
    } else {
        let mut c = command(&py, dir);
        c.args(["-m", "pytest", "-q", "-rxXs", "--no-header"]);
        match run(c, limit) {
            Ok(o) if o.timed_out => out.push(check("tests", CheckStatus::Failed, "timed out after 300 s")),
            Ok(o) if o.ok && o.text.contains(" skipped") => out.push(check("tests", CheckStatus::Unverified, tail(&o.text, 12))),
            Ok(o) if o.ok => out.push(check("tests", CheckStatus::Passed, tail(&o.text, 8))),
            Ok(o) => out.push(check("tests", CheckStatus::Failed, tail(&o.text, 40))),
            Err(e) => out.push(check("tests", CheckStatus::Unverified, e.to_string())),
        }
    }
    out
}

/// Format generated code with `ruff format` when available (readability only).
pub fn format(dir: &Path) -> bool {
    let mut c = command("ruff", dir);
    c.args(["format", "--quiet", "--no-cache", "--line-length", "110", "."]);
    run(c, Duration::from_secs(120)).map(|o| o.ok).unwrap_or(false)
}
