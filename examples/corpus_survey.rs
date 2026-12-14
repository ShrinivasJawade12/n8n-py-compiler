//! Corpus survey: compile every n8n workflow JSON under a directory (in memory, no validation)
//! and rank what blocks conversion. Usage:
//!   cargo run --release --example corpus_survey -- <dir> [report.json]
use n8n2py::backend::{BackendOptions, NodeStatus};
use n8n2py::optimize::OptOptions;
use n8n2py::pipeline::{compile, error_count, source_node_count, CompileOptions};
use std::collections::BTreeMap;
use std::path::Path;

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && !p.ends_with(".git") {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "json") {
                out.push(p);
            }
        }
    }
}

fn bump(m: &mut BTreeMap<String, usize>, k: String) {
    *m.entry(k).or_default() += 1;
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).expect("usage: corpus_survey <dir> [report.json]");
    let mut files = vec![];
    walk(Path::new(dir), &mut files);
    files.sort();
    let opts = CompileOptions { opt: OptOptions::on(), backend: BackendOptions::default(), validate: false, max_repairs: 0 };
    let (mut workflows, mut full, mut not_workflow, mut parse_err, mut panics) = (0, 0, 0, 0, 0);
    let mut node_use: BTreeMap<String, usize> = BTreeMap::new();
    let mut blockers: BTreeMap<String, usize> = BTreeMap::new();
    let mut blocking_wf: BTreeMap<String, usize> = BTreeMap::new();
    let mut expr_problems: BTreeMap<String, usize> = BTreeMap::new();
    let mut single_blocker: BTreeMap<String, usize> = BTreeMap::new();
    let mut ok_types: BTreeMap<String, usize> = BTreeMap::new();
    let mut ok_samples: Vec<String> = vec![];
    let mut src_nodes_ok = 0usize;
    let mut ir_nodes_ok = 0usize;
    for f in &files {
        let Ok(src) = std::fs::read_to_string(f) else { continue };
        let v: serde_json::Value = match serde_json::from_str(&src) {
            Ok(v) => v,
            Err(_) => {
                not_workflow += 1;
                continue;
            }
        };
        let root = v.get("data").unwrap_or(&v);
        if root.get("nodes").and_then(|n| n.as_array()).is_none() {
            not_workflow += 1;
            continue;
        }
        workflows += 1;
        let r = std::panic::catch_unwind(|| compile(&src, &opts));
        let Ok(r) = r else {
            panics += 1;
            eprintln!("PANIC {}", f.display());
            continue;
        };
        let Ok((_, g, _, diags)) = r else {
            parse_err += 1;
            continue;
        };
        let mut wf_block: Vec<String> = vec![];
        for n in root["nodes"].as_array().into_iter().flatten() {
            let t = n.get("type").and_then(|t| t.as_str()).unwrap_or("?");
            if t != "n8n-nodes-base.stickyNote" {
                bump(&mut node_use, t.to_string());
            }
        }
        for n in &g.nodes {
            let short = n.n8n_type.rsplit('.').next().unwrap_or(&n.n8n_type).to_string();
            if n.status == NodeStatus::Unsupported {
                let reason = n.problems.first().cloned().unwrap_or_default();
                let key = if reason.starts_with("parameter") {
                    let r = reason.split(": ").last().unwrap_or("").to_string();
                    bump(&mut expr_problems, r.chars().take(70).collect());
                    "untranslatable expression".to_string()
                } else {
                    format!("{short}@{} — {}", n.type_version, reason.chars().take(90).collect::<String>())
                };
                bump(&mut blockers, key.clone());
                if !wf_block.contains(&key) {
                    wf_block.push(key);
                }
            }
        }
        if error_count(&diags) > 0 {
            wf_block.push("source workflow has error diagnostics (dangling connections / unknown node references)".into());
        } else if source_node_count(&src) > g.nodes.len() && wf_block.is_empty() {
            wf_block.push("some nodes unreachable from any trigger (not migrated)".into());
        }
        if wf_block.is_empty() {
            full += 1;
            src_nodes_ok += root["nodes"].as_array().map_or(0, |a| a.len());
            ir_nodes_ok += g.nodes.len();
            for n in &g.nodes {
                bump(&mut ok_types, n.n8n_type.rsplit('.').next().unwrap_or("").to_string());
            }
            if ok_samples.len() < 8 && g.nodes.len() >= 4 {
                ok_samples.push(format!("{} ({} nodes)", f.display(), g.nodes.len()));
            }
        } else {
            for k in &wf_block {
                bump(&mut blocking_wf, k.clone());
            }
            if wf_block.len() == 1 {
                bump(&mut single_blocker, wf_block[0].clone());
            }
        }
    }
    let top = |m: &BTreeMap<String, usize>, n: usize| {
        let mut v: Vec<(&String, &usize)> = m.iter().collect();
        v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        v.into_iter().take(n).map(|(k, c)| serde_json::json!({"key": k, "count": c})).collect::<Vec<_>>()
    };
    let report = serde_json::json!({
        "files": files.len(), "workflows": workflows, "not_workflows": not_workflow,
        "parse_errors": parse_err, "panics": panics,
        "fully_convertible": full,
        "fully_convertible_pct": if workflows > 0 { (full as f64) * 100.0 / (workflows as f64) } else { 0.0 },
        "top_blockers_by_workflows": top(&blocking_wf, 40),
        "top_sole_blockers (fixing unblocks the workflow)": top(&single_blocker, 25),
        "top_expression_problems": top(&expr_problems, 25),
        "top_node_types": top(&node_use, 60),
        "convertible_node_types": top(&ok_types, 30),
        "convertible_samples": ok_samples,
        "convertible_source_nodes_vs_ir_nodes": [src_nodes_ok, ir_nodes_ok],
    });
    let text = serde_json::to_string_pretty(&report).unwrap();
    match args.get(2) {
        Some(p) => std::fs::write(p, &text).unwrap(),
        None => println!("{text}"),
    }
    eprintln!("{workflows} workflows, {full} fully convertible, {panics} panics, {parse_err} parse errors");
}
