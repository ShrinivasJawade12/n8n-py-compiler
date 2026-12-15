//! The Python runtime library and project templates, embedded in the compiler binary so the
//! single executable can generate complete projects without any other files.

use crate::frontend::ast::TriggerKind;
use crate::ir::IrTrigger;
use std::collections::{BTreeMap, BTreeSet};

macro_rules! rt {
    ($p:literal) => {
        ($p, include_str!(concat!("../../runtime_py/runtime/", $p)))
    };
}

/// Always included.
const CORE: &[(&str, &str)] = &[
    rt!("__init__.py"),
    rt!("jsvalues.py"),
    rt!("jsobjects.py"),
    rt!("jsbuiltins.py"),
    rt!("lodash.py"),
    rt!("binary.py"),
    rt!("items.py"),
    rt!("params.py"),
    rt!("context.py"),
    rt!("engine.py"),
    rt!("credentials.py"),
    rt!("config.py"),
    rt!("nodes/__init__.py"),
    rt!("nodes/triggers.py"),
];

const FLOW: &[(&str, &str)] = &[rt!("nodes/flow.py"), rt!("nodes/conditions.py")];
const DATA: &[(&str, &str)] = &[rt!("nodes/data.py")];
const TRANSFORM: &[(&str, &str)] = &[rt!("nodes/transform.py")];
const FILES: &[(&str, &str)] = &[rt!("nodes/files.py")];
const HTML: &[(&str, &str)] = &[rt!("nodes/html.py")];
const HTTP: &[(&str, &str)] = &[rt!("nodes/http.py")];
const AI: &[(&str, &str)] = &[rt!("nodes/ai.py")];
const SERVICES: &[(&str, &str)] = &[rt!("nodes/services.py")];
const SCHEDULE: &[(&str, &str)] = &[rt!("scheduler.py")];
const WEBHOOK: &[(&str, &str)] = &[rt!("webhook_server.py")];

pub const MAIN: &str = include_str!("../../runtime_py/templates/main.py");
pub const CONFTEST: &str = include_str!("../../runtime_py/templates/conftest.py");
pub const TEST_WORKFLOW: &str = include_str!("../../runtime_py/templates/test_workflow.py");

pub fn add(files: &mut BTreeMap<String, String>, modules: &BTreeSet<&str>, triggers: &[IrTrigger]) {
    let mut sets: Vec<&[(&str, &str)]> = vec![CORE];
    if modules.contains("flow") {
        sets.push(FLOW);
    }
    if modules.contains("data") {
        sets.push(DATA);
    }
    if modules.contains("transform") {
        sets.push(TRANSFORM);
    }
    if modules.contains("files") {
        sets.push(FILES);
    }
    if modules.contains("html") {
        sets.push(HTML);
    }
    if modules.contains("http") {
        sets.push(HTTP);
    }
    if modules.contains("ai") {
        sets.push(AI);
    }
    if modules.contains("services") {
        sets.push(SERVICES);
    }
    if triggers.iter().any(|t| t.kind == TriggerKind::Schedule) {
        sets.push(SCHEDULE);
    }
    if triggers.iter().any(|t| matches!(t.kind, TriggerKind::Webhook | TriggerKind::Chat)) {
        sets.push(WEBHOOK);
    }
    for set in sets {
        for (path, src) in set {
            files.insert(format!("runtime/{path}"), (*src).to_string());
        }
    }
}
