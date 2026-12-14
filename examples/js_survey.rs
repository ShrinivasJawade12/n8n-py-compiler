//! Parse (and, once available, translate) every `.js` file in a folder; rank failures.
//!   cargo run --release --example js_survey -- <dir> [<emit-dir>]
//! With <emit-dir>, each translated snippet is written there as `<name>.py` (for differential tests).
use std::collections::BTreeMap;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: js_survey <dir> [<emit-dir>]");
    let emit = std::env::args().nth(2);
    let mut files: Vec<_> =
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "js")).collect();
    files.sort();
    let (mut parsed, mut translated) = (0, 0);
    let mut parse_errs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut tr_errs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap_or_default();
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        match n8n2py::jsxlate::parser::parse_program(&src) {
            Ok(_) => {
                parsed += 1;
                match n8n2py::jsxlate::translate::translate(&src, n8n2py::jsxlate::translate::Mode::AllItems) {
                    Ok(t) => {
                        translated += 1;
                        if let Some(d) = &emit {
                            let body = n8n2py::backend::py::module(&t.module);
                            let head = "from runtime import jsobjects as O, jsvalues as J\n\n";
                            std::fs::write(std::path::Path::new(d).join(name.replace(".js", ".py")), format!("{head}{body}\n")).unwrap();
                        }
                    }
                    Err(e) => tr_errs.entry(e.chars().take(90).collect()).or_default().push(name),
                }
            }
            Err(e) => {
                let (l, c) = n8n2py::jsxlate::parser::line_col(&src, e.pos);
                parse_errs.entry(e.message.clone()).or_default().push(format!("{name}:{l}:{c}"));
            }
        }
    }
    println!("{} files, {} parsed, {} translated", files.len(), parsed, translated);
    let show = |m: &BTreeMap<String, Vec<String>>, title: &str| {
        let mut v: Vec<_> = m.iter().collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.1.len()));
        println!("== {title}");
        for (k, xs) in v.iter().take(30) {
            println!("{:4} {k}   e.g. {}", xs.len(), xs.iter().take(2).cloned().collect::<Vec<_>>().join(", "));
        }
    };
    show(&parse_errs, "parse errors");
    show(&tr_errs, "translate errors");
}
