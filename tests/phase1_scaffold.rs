use std::collections::HashSet;
use std::fs;

#[test]
fn ir_version() {
    assert!(n8n2py::IR_VERSION.starts_with("1."));
}

#[test]
fn fixtures_are_consistent_n8n_exports() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/workflows");
    let mut count = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let wf: serde_json::Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let nodes = wf["nodes"].as_array().unwrap();
        let names: HashSet<&str> = nodes.iter().map(|n| n["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), nodes.len(), "duplicate names in {path:?}");
        for (src, outs) in wf["connections"].as_object().unwrap() {
            assert!(names.contains(src.as_str()));
            // `main` and AI sub-connections (`ai_languageModel`, `ai_tool`, ...).
            for (_, kind) in outs.as_object().unwrap() {
                for branch in kind.as_array().unwrap() {
                    for c in branch.as_array().unwrap() {
                        assert!(names.contains(c["node"].as_str().unwrap()));
                    }
                }
            }
        }
        count += 1;
    }
    assert!(count >= 5);
}
