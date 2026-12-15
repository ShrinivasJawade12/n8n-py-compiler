//! Local web UI (`n8n2py ui`): a small HTTP server built on `std::net`, serving one embedded
//! page and a JSON API. No external runtime (Python/Node) is needed to use the UI; Python is
//! only used, as in the CLI, to validate generated projects.
//!
//! Security: binds to 127.0.0.1 only; rejects requests whose `Host` is not this server
//! (DNS rebinding) and cross-origin POSTs; request bodies are capped; file reads are limited
//! to names in the job's own generated-file list.
//!
//! API
//! - `GET  /`                          the UI
//! - `POST /api/analyze`               body: workflow JSON → structure + per-node compatibility
//! - `POST /api/jobs?opt=1&stubs=0&validate=1&repairs=2` body: workflow JSON → `{id}`
//! - `GET  /api/jobs/{id}`             state, stage events, status, report
//! - `GET  /api/jobs/{id}/files`       generated file list
//! - `GET  /api/jobs/{id}/file?path=…` one generated file (text)
//! - `GET  /api/jobs/{id}/zip`         the generated project as a ZIP
//! - `GET  /api/jobs/{id}/report`      migration_report.json

pub mod views;
use crate::backend::BackendOptions;
use crate::backend::NodeStatus;
use crate::optimize::OptOptions;
use crate::pipeline::{self, CompileOptions};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const INDEX: &str = include_str!("index.html");
const MAX_BODY: usize = 20 << 20;
const MAX_JOBS: usize = 50;

#[derive(Default)]
struct Job {
    state: &'static str,
    events: Vec<Value>,
    status: Option<String>,
    report: Option<Value>,
    error: Option<String>,
    dir: PathBuf,
    files: Vec<String>,
    created: u64,
}

#[derive(Clone)]
pub struct Server {
    jobs: Arc<Mutex<HashMap<String, Job>>>,
    root: PathBuf,
    port: u16,
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn new_id() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{t}-{}-{n}", std::process::id()).bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: HashMap<String, String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

pub struct Response {
    pub status: u16,
    pub ctype: &'static str,
    pub body: Vec<u8>,
    pub extra: Vec<(String, String)>,
}

impl Response {
    fn json(status: u16, v: &Value) -> Self {
        Self { status, ctype: "application/json; charset=utf-8", body: v.to_string().into_bytes(), extra: vec![] }
    }
    fn error(status: u16, msg: &str) -> Self {
        Self::json(status, &json!({ "error": msg }))
    }
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'+' {
            out.push(b' ');
        } else if b[i] == b'%' && i + 2 < b.len() {
            match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => {
                    out.push(v);
                    i += 2;
                }
                None => out.push(b'%'),
            }
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_request(stream: &mut TcpStream) -> Result<Request, (u16, &'static str)> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|_| (400, "bad request"))?;
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or((400, "bad request"))?.to_string();
    let target = parts.next().ok_or((400, "bad request"))?.to_string();
    let mut headers = HashMap::new();
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).map_err(|_| (400, "bad request"))? == 0 {
            break;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if headers.len() > 100 {
            return Err((431, "too many headers"));
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return Err((413, "workflow too large (limit 20 MB)"));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).map_err(|_| (400, "incomplete body"))?;
    let (path, qs) = target.split_once('?').unwrap_or((&target, ""));
    let query = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect();
    Ok(Request { method, path: path.to_string(), query, headers, body })
}

fn write_response(stream: &mut TcpStream, r: &Response) {
    let reason = match r.status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        r.status,
        r.ctype,
        r.body.len()
    );
    for (k, v) in &r.extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&r.body);
    let _ = stream.flush();
}

fn flag(q: &HashMap<String, String>, k: &str, default: bool) -> bool {
    q.get(k).map_or(default, |v| v == "1" || v == "true")
}

fn kind_str(k: crate::ir::schema::NodeKind) -> &'static str {
    use crate::ir::schema::NodeKind::*;
    match k {
        Trigger => "trigger",
        Action => "action",
        Condition => "condition",
        Transform => "transform",
        Flow => "flow",
        Integration => "integration",
        Sub => "sub",
        Unsupported => "unsupported",
    }
}

/// Structure and per-node compatibility, without writing or running anything.
pub fn analyze(src: &str) -> Value {
    let opts = CompileOptions { opt: OptOptions::on(), backend: BackendOptions::default(), validate: false, max_repairs: 0 };
    let diags: Vec<Value> = match crate::frontend::run(src) {
        Ok(o) => o.diagnostics.iter().map(|d| serde_json::to_value(d).unwrap_or_default()).collect(),
        Err(e) => return json!({ "error": e.to_string() }),
    };
    match pipeline::compile(src, &opts) {
        Ok((ir, g, passes, _)) => {
            let nodes: Vec<Value> = g
                .nodes
                .iter()
                .map(|n| {
                    // For the flowchart view: the node's shape (kind), its output labels and the
                    // Python it compiled to.
                    let irn = ir.nodes.iter().find(|x| x.id == n.id);
                    let code = g.files.get(&format!("workflow/nodes/{}.py", crate::backend::module_name(&n.id)));
                    json!({"id": n.id, "name": n.name, "type": n.n8n_type, "version": n.type_version, "op": n.op,
                           "status": n.status, "problems": n.problems, "differences": n.differences,
                           "kind": irn.map(|x| x.kind), "outputs": irn.map(|x| x.outputs.clone()), "code": code})
                })
                .collect();
            let edges: Vec<Value> = ir.edges.iter().map(|e| json!([e.src, e.src_output, e.dst, e.dst_input])).collect();
            let vnodes: Vec<views::ViewNode> = g
                .nodes
                .iter()
                .map(|n| {
                    let irn = ir.nodes.iter().find(|x| x.id == n.id);
                    views::ViewNode {
                        id: &n.id,
                        name: &n.name,
                        kind: irn.map_or("unsupported", |x| kind_str(x.kind)),
                        status: match n.status {
                            NodeStatus::Partial => "partial",
                            NodeStatus::Stub => "stub",
                            NodeStatus::Unsupported => "unsupported",
                            NodeStatus::Converted => "converted",
                        },
                        type_label: format!("{} v{}", n.n8n_type.rsplit('.').next().unwrap_or(""), n.type_version),
                        outputs: irn.map(|x| x.outputs.clone()).unwrap_or_default(),
                        has_differences: !n.differences.is_empty(),
                    }
                })
                .collect();
            let vedges: Vec<views::ViewEdge> = ir.edges.iter().map(|e| (e.src.as_str(), e.src_output, e.dst.as_str())).collect();
            let opt: Vec<Value> = passes.iter().map(|p| serde_json::to_value(p).unwrap_or_default()).collect();
            json!({"name": ir.meta.name, "nodes": nodes, "edges": edges, "diagnostics": diags, "optimizations": opt,
                   "blocked": g.blocking().len(),
                   "flowchart_svg": views::flowchart_svg(&vnodes, &vedges), "blocks_svg": views::blocks_svg(&vnodes, &vedges)})
        }
        Err(e) => json!({ "error": e.to_string(), "diagnostics": diags }),
    }
}

impl Server {
    pub fn new(port: u16) -> Self {
        let root = std::env::temp_dir().join(format!("n8n2py-ui-{}", std::process::id()));
        Self { jobs: Arc::default(), root, port }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    fn host_ok(&self, req: &Request) -> bool {
        let Some(h) = req.headers.get("host") else { return false };
        [format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)].iter().any(|ok| h.eq_ignore_ascii_case(ok))
    }

    fn origin_ok(&self, req: &Request) -> bool {
        req.headers.get("origin").is_none_or(|o| {
            [format!("http://127.0.0.1:{}", self.port), format!("http://localhost:{}", self.port)]
                .iter()
                .any(|ok| o.eq_ignore_ascii_case(ok))
        })
    }

    fn start_job(&self, src: String, q: &HashMap<String, String>) -> Response {
        let opts = CompileOptions {
            opt: OptOptions { enabled: flag(q, "opt", true), ..OptOptions::on() },
            backend: BackendOptions { allow_stubs: flag(q, "stubs", false), ..Default::default() },
            validate: flag(q, "validate", true),
            max_repairs: q.get("repairs").and_then(|v| v.parse().ok()).unwrap_or(2).min(5),
        };
        let id = new_id();
        let dir = self.root.join(&id).join("project");
        {
            let mut jobs = self.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if jobs.len() >= MAX_JOBS {
                let oldest = jobs.iter().filter(|(_, j)| j.state != "running").min_by_key(|(_, j)| j.created).map(|(k, _)| k.clone());
                match oldest.and_then(|k| jobs.remove(&k)) {
                    Some(j) => {
                        let _ = std::fs::remove_dir_all(j.dir.parent().unwrap_or(&j.dir));
                    }
                    None => return Response::error(409, "too many jobs running"),
                }
            }
            let created = COUNTER.fetch_add(1, Ordering::Relaxed);
            jobs.insert(id.clone(), Job { state: "running", dir: dir.clone(), created, ..Default::default() });
        }
        let jobs = self.jobs.clone();
        let jid = id.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let push = |stage: &str, msg: &str| {
                let mut j = jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(job) = j.get_mut(&jid) {
                    let ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                    job.events.push(json!({"stage": stage, "message": msg, "ms": ms}));
                }
            };
            let result = std::fs::create_dir_all(dir.parent().unwrap_or(&dir))
                .map_err(|e| e.to_string())
                .and_then(|()| pipeline::compile_to_dir_with(&src, &dir, &opts, &push).map_err(|e| e.to_string()));
            let files = crate::zipout::list(&dir).unwrap_or_default();
            let mut j = jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(job) = j.get_mut(&jid) {
                match result {
                    Ok(o) => {
                        job.status = serde_json::to_value(o.status).ok().and_then(|v| v.as_str().map(str::to_string));
                        job.report = Some(o.report);
                        job.state = "done";
                    }
                    Err(e) => {
                        job.error = Some(e);
                        job.state = "error";
                    }
                }
                job.files = files;
            }
        });
        Response::json(202, &json!({ "id": id }))
    }

    fn job_route(&self, id: &str, rest: &str, q: &HashMap<String, String>) -> Response {
        let jobs = self.jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(job) = jobs.get(id) else { return Response::error(404, "no such job") };
        match rest {
            "" => Response::json(
                200,
                &json!({"id": id, "state": job.state, "events": job.events, "status": job.status, "error": job.error,
                        "report": job.report, "files": job.files.len()}),
            ),
            "/files" => Response::json(200, &json!(job.files)),
            "/file" => {
                let Some(p) = q.get("path") else { return Response::error(400, "path required") };
                if !job.files.iter().any(|f| f == p) {
                    return Response::error(404, "no such file");
                }
                match std::fs::read(job.dir.join(p)) {
                    Ok(b) => Response { status: 200, ctype: "text/plain; charset=utf-8", body: b, extra: vec![] },
                    Err(e) => Response::error(404, &e.to_string()),
                }
            }
            "/report" => match &job.report {
                Some(r) => Response {
                    status: 200,
                    ctype: "application/json; charset=utf-8",
                    body: serde_json::to_vec_pretty(r).unwrap_or_default(),
                    extra: vec![("Content-Disposition".into(), "attachment; filename=\"migration_report.json\"".into())],
                },
                None => Response::error(409, "job not finished"),
            },
            "/zip" => {
                if job.state != "done" || job.files.is_empty() {
                    return Response::error(409, "no project to download");
                }
                let name = job.report.as_ref().and_then(|r| r["workflow"]["name"].as_str()).unwrap_or("");
                let slug: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
                let slug = slug.split('_').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("_");
                let slug = if slug.is_empty() { "n8n_migrated_project".to_string() } else { slug };
                match crate::zipout::zip_dir(&job.dir, &slug) {
                    Ok(b) => Response {
                        status: 200,
                        ctype: "application/zip",
                        body: b,
                        extra: vec![("Content-Disposition".into(), format!("attachment; filename=\"{slug}.zip\""))],
                    },
                    Err(e) => Response::error(500, &e.to_string()),
                }
            }
            _ => Response::error(404, "not found"),
        }
    }

    pub fn handle(&self, req: &Request) -> Response {
        if !self.host_ok(req) {
            return Response::error(403, "requests must use http://127.0.0.1 or http://localhost");
        }
        if req.method == "POST" && !self.origin_ok(req) {
            return Response::error(403, "cross-origin request refused");
        }
        let body_str = || String::from_utf8(req.body.clone()).map_err(|_| Response::error(400, "workflow must be UTF-8 JSON"));
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/") => Response {
                status: 200,
                ctype: "text/html; charset=utf-8",
                body: INDEX.as_bytes().to_vec(),
                extra: vec![(
                    "Content-Security-Policy".into(),
                    "default-src 'self'; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; img-src 'self' data:; \
                     connect-src 'self'; frame-ancestors 'none'"
                        .into(),
                )],
            },
            // Code graph of a local folder (the UI's "Code graph" box). Only this machine can ask:
            // the server listens on 127.0.0.1 and checks the Host header.
            ("GET", "/repo") => match req.query.get("path").map(|p| crate::repograph::repo_graph(std::path::Path::new(p))) {
                Some(Ok(g)) => Response {
                    status: 200,
                    ctype: "text/html; charset=utf-8",
                    body: crate::repograph::repo_page(&g).into_bytes(),
                    extra: vec![(
                        "Content-Security-Policy".into(),
                        "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'none'".into(),
                    )],
                },
                Some(Err(e)) => Response::error(400, &e.to_string()),
                None => Response::error(400, "add ?path=<folder>"),
            },
            ("GET", "/api/health") => Response::json(200, &json!({"ok": true, "version": crate::VERSION})),
            ("POST", "/api/analyze") => match body_str() {
                Ok(s) => Response::json(200, &analyze(&s)),
                Err(r) => r,
            },
            ("POST", "/api/jobs") => match body_str() {
                Ok(s) => self.start_job(s, &req.query),
                Err(r) => r,
            },
            ("GET", p) if p.starts_with("/api/jobs/") => {
                let rest = &p["/api/jobs/".len()..];
                let (id, tail) = rest.find('/').map_or((rest, ""), |i| (&rest[..i], &rest[i..]));
                self.job_route(id, tail, &req.query)
            }
            _ => Response::error(404, "not found"),
        }
    }

    /// Bind to 127.0.0.1 (`port` 0 = any free port).
    pub fn bind(port: u16) -> std::io::Result<(TcpListener, Self)> {
        let l = TcpListener::bind(("127.0.0.1", port))?;
        let port = l.local_addr()?.port();
        Ok((l, Self::new(port)))
    }

    /// Serve until the process ends (one thread per connection).
    pub fn serve(self, listener: &TcpListener) {
        for stream in listener.incoming().flatten() {
            let s = self.clone();
            std::thread::spawn(move || {
                let mut stream = stream;
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
                let resp = match read_request(&mut stream) {
                    Ok(req) => s.handle(&req),
                    Err((code, msg)) => Response::error(code, msg),
                };
                write_response(&mut stream, &resp);
            });
        }
    }

    /// Remove this server's temporary job folders.
    pub fn cleanup(&self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_decoding() {
        assert_eq!(super::pct_decode("a%2Fb+c%"), "a/b c%");
        assert_eq!(super::pct_decode("%zz%4"), "%zz%4");
    }
}
