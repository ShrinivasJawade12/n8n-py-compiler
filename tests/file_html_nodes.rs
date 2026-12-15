//! Extract from File, Convert to File, HTML: compile-time handling (ADR-018).
use n8n2py::backend::{BackendOptions, NodeStatus};
use n8n2py::optimize::OptOptions;
use n8n2py::pipeline::{compile, CompileOptions};
use serde_json::{json, Value};

fn node(node: Value) -> (NodeStatus, Vec<String>, Vec<String>) {
    let name = node["name"].as_str().unwrap().to_string();
    let src = json!({
        "nodes": [{"name": "T", "type": "n8n-nodes-base.manualTrigger", "typeVersion": 1}, node],
        "connections": {"T": {"main": [[{"node": name, "type": "main", "index": 0}]]}}
    })
    .to_string();
    let opts = CompileOptions { opt: OptOptions::default(), backend: BackendOptions::default(), validate: false, max_repairs: 0 };
    let g = compile(&src, &opts).unwrap().1;
    let n = g.nodes.into_iter().find(|n| n.name == name).unwrap();
    (n.status, n.problems, n.differences)
}

#[test]
fn unsupported_file_formats_are_refused_by_name() {
    for (ty, op) in [("extractFromFile", "xls"), ("extractFromFile", "fromIcs"), ("convertToFile", "iCal"), ("convertToFile", "rtf")] {
        let (s, p, _) =
            node(json!({"name": "F", "type": format!("n8n-nodes-base.{ty}"), "typeVersion": 1.1, "parameters": {"operation": op}}));
        assert_eq!(s, NodeStatus::Unsupported, "{ty} {op}");
        assert!(p[0].contains(op), "{p:?}");
    }
    let (s, _, _) = node(json!({"name": "F", "type": "n8n-nodes-base.extractFromFile", "typeVersion": 1.2, "parameters": {}}));
    assert_eq!(s, NodeStatus::Converted, "csv is the default operation");
}

#[test]
fn known_differences_keep_the_migration_unverified() {
    // Any listed difference keeps the status from SUCCESS (pipeline::status_of).
    let (s, _, d) =
        node(json!({"name": "P", "type": "n8n-nodes-base.extractFromFile", "typeVersion": 1, "parameters": {"operation": "pdf"}}));
    assert_eq!(s, NodeStatus::Converted);
    assert!(d.iter().any(|x| x.contains("pypdf")), "{d:?}");
    let (_, _, d) =
        node(json!({"name": "J", "type": "n8n-nodes-base.extractFromFile", "typeVersion": 1, "parameters": {"operation": "fromJson"}}));
    assert!(d.is_empty(), "{d:?}");
}

#[test]
fn html_template_placeholders_become_expressions() {
    let (s, p, _) = node(json!({"name": "H", "type": "n8n-nodes-base.html", "typeVersion": 1.2,
        "parameters": {"html": "<b>{{ $json.name }}</b> and {{ $json.n + 1 }}"}}));
    assert_eq!(s, NodeStatus::Converted, "{p:?}");
}
