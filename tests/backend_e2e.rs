//! End-to-end: compile sample workflows to Python projects, run their generated tests, and
//! run the workflows to check n8n semantics. Needs Python >= 3.10 with httpx/fastapi/pytest;
//! without it the Python-executing tests are skipped with a message (never reported as passed).
use n8n2py::backend::{BackendOptions, NodeStatus};
use n8n2py::optimize::OptOptions;
use n8n2py::pipeline::{compile, compile_to_dir, CompileOptions, MigrationStatus};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("tests/fixtures/workflows/{name}.json")).unwrap()
}

fn opts(validate: bool, stubs: bool) -> CompileOptions {
    CompileOptions { opt: OptOptions::on(), backend: BackendOptions { allow_stubs: stubs }, validate }
}

fn dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("n8n2py-e2e-{}-{name}", std::process::id()))
}

/// A fresh (removed) directory.
fn tmp(name: &str) -> PathBuf {
    let d = dir(name);
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn python() -> Option<String> {
    n8n2py::validate::find_python().map(|p| p.0)
}

fn run_workflow(py: &str, d: &Path, input: Option<&str>) -> Value {
    let mut c = Command::new(py);
    c.current_dir(d).args(["main.py", "run"]);
    if let Some(i) = input {
        std::fs::write(d.join("input.json"), i).unwrap();
        c.args(["--input", "input.json"]);
    }
    let o = c.output().unwrap();
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

const SAMPLES: [&str; 4] = ["01_manual_set", "02_webhook_if", "03_schedule_http_switch", "04_loop_code_merge"];

#[test]
fn generation_is_deterministic_and_complete() {
    for f in SAMPLES {
        let src = fixture(f);
        let a = compile(&src, &opts(false, false)).unwrap().1;
        let b = compile(&src, &opts(false, false)).unwrap().1;
        assert_eq!(a.files, b.files, "{f}");
        assert!(a.nodes.iter().all(|n| n.status == NodeStatus::Converted), "{f}: {:?}", a.nodes);
        for key in ["main.py", "workflow/graph.py", "requirements.txt", ".env.example", "tests/test_workflow.py"] {
            assert!(a.files.contains_key(key), "{f}: {key}");
        }
    }
}

#[test]
fn only_needed_runtime_modules_are_generated() {
    let g = compile(&fixture("01_manual_set"), &opts(false, false)).unwrap().1;
    assert!(g.files.contains_key("runtime/nodes/data.py"));
    for absent in ["runtime/nodes/http.py", "runtime/nodes/flow.py", "runtime/webhook_server.py", "runtime/scheduler.py"] {
        assert!(!g.files.contains_key(absent), "{absent}");
    }
    assert_eq!(g.files["requirements.txt"].lines().filter(|l| !l.starts_with('#')).count(), 0);
    let g = compile(&fixture("03_schedule_http_switch"), &opts(false, false)).unwrap().1;
    assert!(g.files.contains_key("runtime/nodes/http.py") && g.files.contains_key("runtime/scheduler.py"));
    assert!(g.files["requirements.txt"].contains("httpx"));
    assert!(g.files[".env.example"].contains("CRED_HTTPHEADERAUTH_ORDERS_API_VALUE="));
}

#[test]
fn unsupported_node_blocks_unless_stubs_allowed() {
    let out = tmp("blocked");
    let o = compile_to_dir(&fixture("05_unsupported_node"), &out, &opts(false, false)).unwrap();
    assert_eq!(o.status, MigrationStatus::Blocked);
    assert!(!out.join("main.py").exists(), "no project for blocked migrations");
    assert!(out.join("migration_report.json").exists());
    let out2 = tmp("stubs");
    let o = compile_to_dir(&fixture("05_unsupported_node"), &out2, &opts(python().is_some(), true)).unwrap();
    assert_eq!(o.status, MigrationStatus::Partial, "{:#}", o.report["validation"]);
    let stub = std::fs::read_to_string(out2.join("workflow/nodes/node_some_vendor.py")).unwrap();
    assert!(stub.contains("raise NotImplementedError"));
}

#[test]
fn refuses_to_overwrite_foreign_directory() {
    let out = tmp("foreign");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("important.txt"), "keep me").unwrap();
    assert!(compile_to_dir(&fixture("01_manual_set"), &out, &opts(false, false)).is_err());
    assert!(out.join("important.txt").exists());
}

#[test]
fn untranslatable_expression_is_reported_not_guessed() {
    let src = json!({"nodes": [
        {"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1},
        {"name": "S", "type": "n8n-nodes-base.set", "typeVersion": 3.4, "parameters": {"assignments": {"assignments": [
            {"name": "x", "value": "={{ 'a' in $json }}", "type": "string"}]}}}],
        "connections": {"T": {"main": [[{"node": "S", "type": "main", "index": 0}]]}}})
    .to_string();
    let g = compile(&src, &opts(false, false)).unwrap().1;
    let s = g.nodes.iter().find(|n| n.id == "s").unwrap();
    assert_eq!(s.status, NodeStatus::Unsupported);
    assert!(s.problems[0].contains("operator 'in'"), "{:?}", s.problems);
    let g = compile(&src, &opts(false, true)).unwrap().1;
    assert_eq!(g.nodes.iter().find(|n| n.id == "s").unwrap().status, NodeStatus::Partial);
}

#[test]
fn unsupported_node_version_is_reported() {
    let src = json!({"nodes": [
        {"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1},
        {"name": "H", "type": "n8n-nodes-base.httpRequest", "typeVersion": 1, "parameters": {"url": "https://x"}}],
        "connections": {"T": {"main": [[{"node": "H", "type": "main", "index": 0}]]}}})
    .to_string();
    let g = compile(&src, &opts(false, false)).unwrap().1;
    let h = g.nodes.iter().find(|n| n.id == "h").unwrap();
    assert_eq!(h.status, NodeStatus::Unsupported);
    assert!(h.problems[0].contains("version 1 is not supported"), "{:?}", h.problems);
}

#[test]
fn generated_projects_pass_their_tests_and_match_n8n_semantics() {
    let Some(py) = python() else {
        eprintln!("SKIPPED: no Python >= 3.10; generated projects were not executed");
        return;
    };
    for f in SAMPLES {
        let o = compile_to_dir(&fixture(f), &tmp(f), &opts(true, false)).unwrap();
        if o.status == MigrationStatus::Unverified {
            eprintln!("SKIPPED {f}: {:#}", o.report["not_verified"]);
            return;
        }
        assert_eq!(o.status, MigrationStatus::Success, "{f}: {:#}", o.report["validation"]);
    }
    // 01: `{{ $json.name ?? 'world' }}`
    let r = run_workflow(&py, &dir("01_manual_set"), None);
    assert_eq!(r["output"], json!([{"json": {"greeting": "Hello world"}}]));
    // 02: IF with strict number comparison; Set 3.4 keeps only assigned fields.
    let d = dir("02_webhook_if");
    let r = run_workflow(&py, &d, Some(r#"[{"body": {"amount": 1500}}]"#));
    assert_eq!(r["executed"], json!(["webhook", "is_vip", "vip"]));
    assert_eq!(r["output"], json!([{"json": {"tier": "vip"}}]));
    let r = run_workflow(&py, &d, Some(r#"[{"body": {"amount": 10}}]"#));
    assert_eq!(r["executed"], json!(["webhook", "is_vip", "regular"]));
    let r = run_workflow(&py, &d, Some(r#"[{"body": {"amount": "1500"}}]"#));
    assert!(r["error"].as_str().unwrap().contains("Wrong type"), "{r}");
    // 03: pinned HTTP response -> Split Out -> Switch rules + fallback output, with the
    // header credential read from the environment.
    let script = "import json, os\nfrom tests.test_workflow import run_trigger, FIXTURES\nos.environ.update(FIXTURES['env'])\nr = run_trigger('schedule_trigger')\nprint(json.dumps({k: [i['json']['id'] for i in r.items(k)] for k in ('paid', 'refunded', 'other')}))\n";
    let o = Command::new(&py).current_dir(dir("03_schedule_http_switch")).args(["-c", script]).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        r#"{"paid": [1], "refunded": [2], "other": [3]}"#,
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    // 04: the loop body outputs nothing for the last batch, so the loop stops (n8n behaviour)
    // and Merge runs with the data it has.
    let r = run_workflow(&py, &dir("04_loop_code_merge"), None);
    assert_eq!(r["last_node"], "merge");
    assert_eq!(r["output"].as_array().unwrap().len(), 5);
}

#[test]
fn webhook_server_responds_with_last_node_output() {
    let Some(py) = python() else {
        eprintln!("SKIPPED: no Python");
        return;
    };
    let out = tmp("webhook");
    compile_to_dir(&fixture("02_webhook_if"), &out, &opts(false, false)).unwrap();
    let script = "from fastapi.testclient import TestClient\nfrom runtime.webhook_server import build_app\nfrom workflow.graph import WORKFLOW, TRIGGERS\nhooks=[dict(node=k, **v) for k, v in TRIGGERS.items()]\nc=TestClient(build_app(WORKFLOW, hooks))\nr=c.post('/webhook/lead', json={'amount': 2000})\nprint(r.status_code, r.json())\n";
    let o = Command::new(&py).current_dir(&out).args(["-c", script]).output().unwrap();
    if String::from_utf8_lossy(&o.stderr).contains("No module named") {
        eprintln!("SKIPPED: fastapi/httpx not installed");
        return;
    }
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "200 {'tier': 'vip'}", "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn runtime_unit_tests_pass() {
    let Some(py) = python() else {
        eprintln!("SKIPPED: no Python");
        return;
    };
    let o = Command::new(&py).args(["-m", "pytest", "-q", "-p", "no:cacheprovider", "runtime_py/tests"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
}
