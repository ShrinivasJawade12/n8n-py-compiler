//! `n8n2py graph <folder>`: look at a code base and draw every function as a flowchart and as
//! blocks, linked to its source lines (ADR-020).
//!
//! Python is read with a small indentation-aware statement scanner (strings, comments,
//! brackets and line continuations handled), then each function body becomes a control-flow
//! graph: a decision per `if`/`elif`/`match`, a loop node per `for`/`while` with its back edge,
//! `try` with one output per handler, `return`/`raise` ending the path. Expressions are shown as
//! written, never interpreted. Nothing in the folder is executed.
use crate::server::views::{self, ViewEdge, ViewNode};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Folders never read.
const SKIP_DIRS: &[&str] =
    &[".git", ".hg", ".svn", "node_modules", "venv", ".venv", "env", "target", "__pycache__", "dist", "build", ".tox", ".mypy_cache"];
/// Limits so a huge repository still gives a usable page.
pub const MAX_FILES: usize = 2000;
pub const MAX_FUNCTIONS: usize = 3000;
const MAX_FILE_BYTES: u64 = 1_000_000;

// ----------------------------------------------------------------------------- scanning

/// One logical line: physical lines joined across brackets, continuations and long strings.
#[derive(Debug, Clone)]
struct Line {
    indent: usize,
    text: String,
    line: usize,
}

fn logical_lines(src: &str) -> Vec<Line> {
    let mut out = vec![];
    let mut buf = String::new();
    let (mut depth, mut start, mut indent) = (0i32, 0usize, 0usize);
    let mut in_str: Option<(char, bool)> = None; // (quote, triple)
    for (no, raw) in src.lines().enumerate() {
        let no = no + 1;
        if buf.is_empty() && in_str.is_none() {
            let t = raw.trim_start();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            indent = raw.len() - t.len();
            start = no;
        }
        let chars: Vec<char> = raw.chars().collect();
        let mut i = if buf.is_empty() && in_str.is_none() { indent } else { 0 };
        let mut cont = false;
        while i < chars.len() {
            let c = chars[i];
            if let Some((q, triple)) = in_str {
                buf.push(c);
                if c == '\\' && i + 1 < chars.len() {
                    buf.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if c == q {
                    if !triple {
                        in_str = None;
                    } else if i + 2 < chars.len() + 0 && chars.get(i + 1) == Some(&q) && chars.get(i + 2) == Some(&q) {
                        buf.push(q);
                        buf.push(q);
                        i += 2;
                        in_str = None;
                    }
                }
                i += 1;
                continue;
            }
            match c {
                '#' => break,
                '"' | '\'' => {
                    let triple = chars.get(i + 1) == Some(&c) && chars.get(i + 2) == Some(&c);
                    if triple {
                        buf.push(c);
                        buf.push(c);
                        i += 2;
                    }
                    buf.push(c);
                    in_str = Some((c, triple));
                    i += 1;
                    continue;
                }
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                '\\' if i == chars.len() - 1 => {
                    cont = true;
                    break;
                }
                _ => {}
            }
            buf.push(c);
            i += 1;
        }
        if let Some((_, triple)) = in_str {
            if triple {
                buf.push('\n');
                continue;
            }
            in_str = None; // unterminated short string: end it at the line end
        }
        if depth > 0 || cont {
            buf.push(' ');
            continue;
        }
        let text = buf.trim().to_string();
        buf.clear();
        depth = 0;
        if !text.is_empty() {
            out.push(Line { indent, text, line: start });
        }
    }
    if !buf.trim().is_empty() {
        out.push(Line { indent, text: buf.trim().to_string(), line: start });
    }
    out
}

/// The position of the colon ending a compound statement's header (outside brackets,
/// strings and lambdas), if any.
fn header_colon(text: &str) -> Option<usize> {
    let (mut depth, mut q, mut lambdas) = (0i32, None::<char>, 0);
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if let Some(qc) = q {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == qc {
                q = None;
            }
        } else {
            match c {
                '"' | '\'' => q = Some(c),
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                'l' if depth == 0 && text[i..].starts_with("lambda") && (i == 0 || !is_ident(b[i - 1] as char)) => lambdas += 1,
                ':' if depth == 0 => {
                    if b.get(i + 1) == Some(&b'=') {
                        i += 2;
                        continue;
                    }
                    if lambdas > 0 {
                        lambdas -= 1;
                    } else {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

const COMPOUND: &[&str] =
    &["if", "elif", "else", "for", "async for", "while", "try", "except", "finally", "with", "async with", "def", "async def", "class", "match", "case"];

fn keyword(text: &str) -> Option<&'static str> {
    let mut found = None;
    for k in COMPOUND {
        if text == *k || text.starts_with(&format!("{k} ")) || text.starts_with(&format!("{k}:")) || text.starts_with(&format!("{k}(")) {
            // Prefer the longest match ("async def" over nothing).
            if found.is_none_or(|f: &str| k.len() > f.len()) {
                found = Some(*k);
            }
        }
    }
    found
}

#[derive(Debug, Clone)]
struct Stmt {
    /// "" for a simple statement, else the compound keyword.
    kw: &'static str,
    /// The header without the keyword and colon, or the whole simple statement.
    text: String,
    line: usize,
    body: Vec<Stmt>,
}

fn parse_block(lines: &[Line], i: &mut usize, indent: usize) -> Vec<Stmt> {
    let mut out = vec![];
    while *i < lines.len() && lines[*i].indent >= indent {
        if lines[*i].indent > indent {
            // Unexpected indentation (e.g. after a decorator): treat it as part of this block.
            let deeper = lines[*i].indent;
            out.extend(parse_block(lines, i, deeper));
            continue;
        }
        let l = &lines[*i];
        *i += 1;
        if l.text.starts_with('@') {
            continue; // decorators
        }
        match (keyword(&l.text), header_colon(&l.text)) {
            (Some(kw), Some(colon)) => {
                let head = l.text[kw.len()..colon].trim().to_string();
                let rest = l.text[colon + 1..].trim();
                let body = if !rest.is_empty() {
                    // One-line body: `if x: return y` (several statements split by `;`).
                    rest.split(';').filter(|s| !s.trim().is_empty()).map(|s| simple(s.trim(), l.line)).collect()
                } else if *i < lines.len() && lines[*i].indent > indent {
                    let deeper = lines[*i].indent;
                    parse_block(lines, i, deeper)
                } else {
                    vec![]
                };
                out.push(Stmt { kw, text: head, line: l.line, body });
            }
            _ => out.push(simple(&l.text, l.line)),
        }
    }
    out
}

fn simple(text: &str, line: usize) -> Stmt {
    Stmt { kw: "", text: text.to_string(), line, body: vec![] }
}

// ----------------------------------------------------------------------------- functions

#[derive(Debug, Clone)]
pub struct Function {
    pub qualname: String,
    pub signature: String,
    pub line: usize,
    pub end_line: usize,
    body: Vec<Stmt>,
}

fn last_line(stmts: &[Stmt]) -> usize {
    stmts.last().map_or(0, |s| last_line(&s.body).max(s.line))
}

fn collect_functions(stmts: &[Stmt], prefix: &str, out: &mut Vec<Function>) {
    for s in stmts {
        match s.kw {
            "def" | "async def" => {
                let name = s.text.split('(').next().unwrap_or("").trim();
                let q = if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") };
                out.push(Function {
                    qualname: q.clone(),
                    signature: format!("{} {}", s.kw, s.text),
                    line: s.line,
                    end_line: last_line(&s.body).max(s.line),
                    body: s.body.clone(),
                });
                collect_functions(&s.body, &q, out);
            }
            "class" => {
                let name = s.text.split(['(', ':']).next().unwrap_or("").trim();
                let q = if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") };
                collect_functions(&s.body, &q, out);
            }
            _ => collect_functions(&s.body, prefix, out),
        }
    }
}

pub fn python_functions(src: &str) -> Vec<Function> {
    let lines = logical_lines(src);
    let mut i = 0;
    let stmts = parse_block(&lines, &mut i, 0);
    let mut out = vec![];
    collect_functions(&stmts, "", &mut out);
    out
}

// ----------------------------------------------------------------------------- control flow

/// A graph node: what the shared views draw.
#[derive(Debug, Clone)]
pub struct FlowNode {
    pub id: String,
    pub label: String,
    pub kind: &'static str,
    pub outputs: Vec<String>,
    pub line: usize,
}

#[derive(Default)]
pub struct Flow {
    pub nodes: Vec<FlowNode>,
    pub edges: Vec<(String, usize, String)>,
}

type Exits = Vec<(String, usize)>;

struct LoopCtx {
    head: String,
    breaks: Exits,
}

impl Flow {
    fn add(&mut self, label: &str, kind: &'static str, outputs: &[&str], line: usize, preds: &Exits) -> String {
        let id = format!("n{}", self.nodes.len());
        self.nodes.push(FlowNode { id: id.clone(), label: label.to_string(), kind, outputs: outputs.iter().map(|s| s.to_string()).collect(), line });
        for (p, o) in preds {
            self.edges.push((p.clone(), *o, id.clone()));
        }
        id
    }

    fn link(&mut self, preds: &Exits, to: &str) {
        for (p, o) in preds {
            self.edges.push((p.clone(), *o, to.to_string()));
        }
    }

    fn seq(&mut self, stmts: &[Stmt], mut preds: Exits, loops: &mut Vec<LoopCtx>) -> Exits {
        let mut k = 0;
        while k < stmts.len() {
            let s = &stmts[k];
            match s.kw {
                "if" => {
                    // if / elif* / else? chain.
                    let d = self.add(&s.text, "condition", &["true", "false"], s.line, &preds);
                    let mut exits = self.seq(&s.body, vec![(d.clone(), 0)], loops);
                    let mut open = vec![(d, 1)];
                    while k + 1 < stmts.len() && matches!(stmts[k + 1].kw, "elif" | "else") {
                        k += 1;
                        let c = &stmts[k];
                        if c.kw == "elif" {
                            let d2 = self.add(&c.text, "condition", &["true", "false"], c.line, &open);
                            exits.extend(self.seq(&c.body, vec![(d2.clone(), 0)], loops));
                            open = vec![(d2, 1)];
                        } else {
                            exits.extend(self.seq(&c.body, open.clone(), loops));
                            open = vec![];
                        }
                    }
                    exits.extend(open);
                    preds = exits;
                }
                "for" | "async for" | "while" => {
                    let label = if s.kw == "while" { format!("while {}", s.text) } else { format!("{} {}", s.kw, s.text) };
                    let head = self.add(&label, "flow", &["repeat", "done"], s.line, &preds);
                    loops.push(LoopCtx { head: head.clone(), breaks: vec![] });
                    let body_end = self.seq(&s.body, vec![(head.clone(), 0)], loops);
                    self.link(&body_end, &head);
                    let ctx = loops.pop().unwrap();
                    let mut exits = vec![(head, 1)];
                    if k + 1 < stmts.len() && stmts[k + 1].kw == "else" {
                        k += 1;
                        exits = self.seq(&stmts[k].body, exits, loops);
                    }
                    exits.extend(ctx.breaks);
                    preds = exits;
                }
                "try" => {
                    let mut handlers = vec![];
                    let mut j = k + 1;
                    while j < stmts.len() && matches!(stmts[j].kw, "except" | "else" | "finally") {
                        handlers.push(&stmts[j]);
                        j += 1;
                    }
                    let excepts: Vec<&Stmt> = handlers.iter().copied().filter(|h| h.kw == "except").collect();
                    let labels: Vec<String> = std::iter::once("try".to_string())
                        .chain(excepts.iter().map(|h| if h.text.is_empty() { "except".into() } else { format!("except {}", h.text) }))
                        .collect();
                    let lrefs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                    let t = self.add("try", "flow", &lrefs, s.line, &preds);
                    let mut exits = self.seq(&s.body, vec![(t.clone(), 0)], loops);
                    if let Some(e) = handlers.iter().find(|h| h.kw == "else") {
                        exits = self.seq(&e.body, exits, loops);
                    }
                    for (n, h) in excepts.iter().enumerate() {
                        exits.extend(self.seq(&h.body, vec![(t.clone(), n + 1)], loops));
                    }
                    if let Some(f) = handlers.iter().find(|h| h.kw == "finally") {
                        let fin = self.add("finally", "action", &["main"], f.line, &exits);
                        exits = self.seq(&f.body, vec![(fin, 0)], loops);
                    }
                    k = j - 1;
                    preds = exits;
                }
                "match" => {
                    let cases: Vec<&Stmt> = s.body.iter().filter(|c| c.kw == "case").collect();
                    let labels: Vec<String> = cases.iter().map(|c| format!("case {}", c.text)).collect();
                    let lrefs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                    let m = self.add(&format!("match {}", s.text), "condition", &lrefs, s.line, &preds);
                    let mut exits = vec![];
                    for (n, c) in cases.iter().enumerate() {
                        exits.extend(self.seq(&c.body, vec![(m.clone(), n)], loops));
                    }
                    if !cases.iter().any(|c| c.text.trim() == "_") {
                        exits.push((m, cases.len().saturating_sub(1)));
                    }
                    preds = exits;
                }
                "with" | "async with" => {
                    let w = self.add(&format!("{} {}", s.kw, s.text), "action", &["main"], s.line, &preds);
                    preds = self.seq(&s.body, vec![(w, 0)], loops);
                }
                "def" | "async def" | "class" => {
                    let name = s.text.split(['(', ':']).next().unwrap_or("").trim();
                    let n = self.add(&format!("{} {name}", if s.kw == "class" { "class" } else { "def" }), "sub", &["main"], s.line, &preds);
                    preds = vec![(n, 0)];
                }
                // Clauses without their opening statement (malformed code): draw their bodies.
                "elif" | "else" | "except" | "finally" | "case" => preds = self.seq(&s.body, preds, loops),
                _ => {
                    let t = s.text.as_str();
                    let word = t.split([' ', '(']).next().unwrap_or("");
                    match word {
                        "pass" | "..." => {}
                        "break" => {
                            if let Some(l) = loops.last_mut() {
                                l.breaks.extend(preds.drain(..));
                            }
                        }
                        "continue" => {
                            if let Some(l) = loops.last() {
                                let head = l.head.clone();
                                self.link(&preds, &head);
                                preds.clear();
                            }
                        }
                        "return" | "raise" => {
                            self.add(t, "action", &["main"], s.line, &preds);
                            preds.clear(); // a sink: the views connect it to End
                        }
                        _ => {
                            let io = word == "print" || word == "input" || word == "await" || word == "yield" || t.contains("= await ");
                            let n = self.add(t, if io { "integration" } else { "transform" }, &["main"], s.line, &preds);
                            preds = vec![(n, 0)];
                        }
                    }
                }
            }
            k += 1;
        }
        preds
    }
}

pub fn function_flow(f: &Function) -> Flow {
    let mut flow = Flow::default();
    let mut loops = vec![];
    flow.seq(&f.body, vec![], &mut loops);
    // Unreachable code after return/raise/continue has no entry edge; the views start each such
    // piece from Start, which shows it as its own path.
    flow
}

fn svgs(flow: &Flow) -> (String, String) {
    let nodes: Vec<ViewNode> = flow
        .nodes
        .iter()
        .map(|n| ViewNode {
            id: &n.id,
            name: &n.label,
            kind: n.kind,
            status: "converted",
            type_label: format!("line {}", n.line),
            outputs: n.outputs.clone(),
            has_differences: false,
        })
        .collect();
    let edges: Vec<ViewEdge> = flow.edges.iter().map(|(s, o, d)| (s.as_str(), *o, d.as_str())).collect();
    (views::flowchart_svg(&nodes, &edges), views::blocks_svg(&nodes, &edges))
}

// ----------------------------------------------------------------------------- repository

fn walk(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= MAX_FILES {
            return;
        }
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            continue; // never leave the folder through a link
        }
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                walk(&p, root, out);
            }
        } else if name.ends_with(".py") && e.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES) {
            out.push(p);
        }
    }
}

/// Every function of every Python file under `root`, as JSON for the page:
/// `{root, files: [{path, source, functions: [{name, signature, line, end_line, flowchart_svg,
/// blocks_svg, lines: {node id: source line}}]}], counts, truncated}`.
pub fn repo_graph(root: &Path) -> anyhow::Result<Value> {
    anyhow::ensure!(root.is_dir(), "not a folder: {}", root.display());
    let mut files = vec![];
    walk(root, root, &mut files);
    let mut out = vec![];
    let (mut nfun, mut truncated) = (0usize, files.len() >= MAX_FILES);
    for p in &files {
        let Ok(src) = std::fs::read_to_string(p) else { continue };
        let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let mut funs = vec![];
        for f in python_functions(&src) {
            if nfun >= MAX_FUNCTIONS {
                truncated = true;
                break;
            }
            nfun += 1;
            let flow = function_flow(&f);
            let (chart, blocks) = svgs(&flow);
            let lines: serde_json::Map<String, Value> = flow.nodes.iter().map(|n| (n.id.clone(), json!(n.line))).collect();
            funs.push(json!({"name": f.qualname, "signature": f.signature, "line": f.line, "end_line": f.end_line,
                             "flowchart_svg": chart, "blocks_svg": blocks, "lines": lines}));
        }
        if !funs.is_empty() {
            out.push(json!({"path": rel, "source": src, "functions": funs}));
        }
    }
    Ok(json!({"root": root.display().to_string(), "files": out, "counts": {"files": files.len(), "functions": nfun}, "truncated": truncated}))
}

/// A self-contained HTML page (no network, no libraries) for a repository graph.
pub fn repo_page(graph: &Value) -> String {
    // `</` cannot end the script early once escaped.
    let data = graph.to_string().replace("</", "<\\/");
    include_str!("server/repo.html").replace("/*GRAPH_DATA*/null", &data)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
import os

@decorator
def classify(items, limit=10):
    """Doc string with a colon: and (brackets
    over lines)."""
    total = 0
    for x in items:
        if x < 0:
            continue
        elif x > limit:
            break
        else:
            total += x
    else:
        print("no break")
    try:
        os.remove("f")
    except OSError as e:
        raise ValueError(e)
    finally:
        cleanup()
    return total

class Box:
    async def get(self, key: str) -> dict:
        while True:
            v = await fetch(
                key,
            )
            if v: return v
"#;

    #[test]
    fn functions_and_classes_are_found() {
        let fs = python_functions(SRC);
        let names: Vec<&str> = fs.iter().map(|f| f.qualname.as_str()).collect();
        assert_eq!(names, ["classify", "Box.get"]);
        assert_eq!(fs[0].line, 5);
        assert!(fs[1].signature.starts_with("async def get(self, key: str) -> dict"));
    }

    #[test]
    fn control_flow_shapes_and_edges() {
        let fs = python_functions(SRC);
        let flow = function_flow(&fs[0]);
        let find = |label: &str| flow.nodes.iter().find(|n| n.label == label).unwrap_or_else(|| panic!("{label}: {:?}", flow.nodes));
        assert_eq!(find("for x in items").kind, "flow");
        assert_eq!(find("x < 0").outputs, ["true", "false"]);
        assert_eq!(find("try").outputs, ["try", "except OSError as e"]);
        let head = find("for x in items").id.clone();
        let cont = find("x < 0").id.clone();
        assert!(flow.edges.contains(&(cont, 0, head.clone())), "continue goes back to the loop");
        let add = find("total += x").id.clone();
        assert!(flow.edges.contains(&(add, 0, head)), "end of body loops back");
        assert!(flow.edges.iter().all(|(s, ..)| s != &find("return total").id), "return ends the path");
        let docstring = flow.nodes.iter().any(|n| n.label.starts_with("\"\"\"Doc string"));
        assert!(docstring, "the multi-line docstring is one statement");
        let g = function_flow(&fs[1]);
        assert!(g.nodes.iter().any(|n| n.label.starts_with("v = await fetch(") && n.kind == "integration"));
        assert!(g.nodes.iter().any(|n| n.label == "v" && n.kind == "condition"));
    }

    #[test]
    fn walrus_lambda_and_slices_are_not_headers() {
        assert_eq!(header_colon("if (n := len(a)) > 1:"), Some(20));
        assert_eq!(header_colon("for f in sorted(xs, key=lambda x: x[1:]):"), Some(41));
        assert_eq!(header_colon("x = d['a:b']"), None);
    }
}
