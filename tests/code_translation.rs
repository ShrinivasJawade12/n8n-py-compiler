//! Phase 6: every Code-node test snippet translates, and (when Node.js and Python are present)
//! gives the same result as Node.js on the same items.
use n8n2py::jsxlate::translate::{translate, Mode};
use std::process::Command;

fn snippets() -> Vec<std::path::PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir("tests/fixtures/code_snippets")
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "js"))
        .collect();
    v.sort();
    v
}

#[test]
fn all_snippets_translate() {
    for f in snippets() {
        let src = std::fs::read_to_string(&f).unwrap();
        translate(&src, Mode::AllItems).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
    }
}

#[test]
fn snippets_match_nodejs() {
    let have = |c: &str| Command::new(c).arg("--version").output().is_ok_and(|o| o.status.success());
    if !have("node") || !have("python") {
        eprintln!("skipped: node or python not available");
        return;
    }
    let out = std::env::temp_dir().join(format!("n8n2py-diff-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    for f in snippets() {
        let t = translate(&std::fs::read_to_string(&f).unwrap(), Mode::AllItems).unwrap();
        let body = n8n2py::backend::py::module(&t.module);
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        std::fs::write(out.join(format!("{name}.py")), format!("from runtime import jsobjects as O, jsvalues as J\n\n{body}\n")).unwrap();
    }
    let r =
        Command::new("python").args(["-I", "tools/differential/compare.py", "tests/fixtures/code_snippets"]).arg(&out).output().unwrap();
    let report = std::fs::read_to_string(out.join("_differential.json")).unwrap_or_default();
    assert!(r.status.success(), "{}\n{}", String::from_utf8_lossy(&r.stdout), report);
}
