//! Phase 8: the local UI server, over real TCP.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn start() -> u16 {
    let (l, s) = n8n2py::server::Server::bind(0).unwrap();
    let port = s.port();
    std::thread::spawn(move || s.serve(&l));
    port
}

fn http(port: u16, method: &str, path: &str, host: Option<&str>, origin: Option<&str>, body: &[u8]) -> (u16, Vec<u8>, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let host = host.map_or(format!("127.0.0.1:{port}"), str::to_string);
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n", body.len());
    if let Some(o) = origin {
        req.push_str(&format!("Origin: {o}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut buf = vec![];
    s.read_to_end(&mut buf).unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    let status = head[9..12].parse().unwrap();
    (status, buf[split + 4..].to_vec(), head)
}

fn json(b: &[u8]) -> serde_json::Value {
    serde_json::from_slice(b).unwrap()
}

#[test]
fn ui_page_and_security_checks() {
    let p = start();
    let (st, body, head) = http(p, "GET", "/", None, None, b"");
    assert_eq!(st, 200);
    assert!(String::from_utf8_lossy(&body).contains("n8n2py"));
    assert!(head.contains("Content-Security-Policy"));
    // DNS-rebinding: foreign Host header refused.
    assert_eq!(http(p, "GET", "/api/health", Some("evil.example:80"), None, b"").0, 403);
    // Cross-origin POST refused.
    assert_eq!(http(p, "POST", "/api/analyze", None, Some("http://evil.example"), b"{}").0, 403);
    assert_eq!(http(p, "GET", "/nope", None, None, b"").0, 404);
}

#[test]
fn analyze_reports_compatibility() {
    let p = start();
    let wf = std::fs::read("tests/fixtures/workflows/05_unsupported_node.json").unwrap();
    let (st, body, _) = http(p, "POST", "/api/analyze", None, Some(&format!("http://127.0.0.1:{p}")), &wf);
    assert_eq!(st, 200);
    let a = json(&body);
    assert!(a["blocked"].as_u64().unwrap() >= 1, "{a}");
    assert!(a["nodes"].as_array().unwrap().iter().any(|n| n["status"] == "unsupported"));
    let (_, body, _) = http(p, "POST", "/api/analyze", None, None, b"not json");
    assert!(json(&body)["error"].is_string());
}

#[test]
fn job_runs_and_serves_files_zip_and_report() {
    let p = start();
    let wf = std::fs::read("tests/fixtures/workflows/02_webhook_if.json").unwrap();
    let (st, body, _) = http(p, "POST", "/api/jobs?validate=0", None, None, &wf);
    assert_eq!(st, 202);
    let id = json(&body)["id"].as_str().unwrap().to_string();
    let t = Instant::now();
    let job = loop {
        let j = json(&http(p, "GET", &format!("/api/jobs/{id}"), None, None, b"").1);
        if j["state"] != "running" {
            break j;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "job did not finish");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(job["state"], "done", "{job}");
    let stages: Vec<&str> = job["events"].as_array().unwrap().iter().map(|e| e["stage"].as_str().unwrap()).collect();
    for s in ["parse", "ir", "codegen", "write", "security", "done"] {
        assert!(stages.contains(&s), "missing stage {s}: {stages:?}");
    }
    let files = json(&http(p, "GET", &format!("/api/jobs/{id}/files"), None, None, b"").1);
    let files: Vec<String> = files.as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
    assert!(files.contains(&"workflow/graph.py".to_string()), "{files:?}");
    let (st, code, _) = http(p, "GET", &format!("/api/jobs/{id}/file?path=workflow%2Fgraph.py"), None, None, b"");
    assert_eq!(st, 200);
    assert!(String::from_utf8_lossy(&code).contains("WORKFLOW"));
    // Only listed files are served: no path traversal.
    for bad in ["..%2F..%2FCargo.toml", "%2Fetc%2Fpasswd", "C%3A%5CWindows%5Cwin.ini"] {
        assert_eq!(http(p, "GET", &format!("/api/jobs/{id}/file?path={bad}"), None, None, b"").0, 404);
    }
    let (st, zip, head) = http(p, "GET", &format!("/api/jobs/{id}/zip"), None, None, b"");
    assert_eq!(st, 200);
    assert!(head.contains("application/zip") && zip.starts_with(b"PK\x03\x04"));
    assert_eq!(u16::from_le_bytes([zip[zip.len() - 12], zip[zip.len() - 11]]) as usize, files.len(), "entry count");
    let (st, rep, _) = http(p, "GET", &format!("/api/jobs/{id}/report"), None, None, b"");
    assert_eq!(st, 200);
    assert!(json(&rep)["validation"].is_array());
    assert_eq!(http(p, "GET", "/api/jobs/0000/files", None, None, b"").0, 404);
}
