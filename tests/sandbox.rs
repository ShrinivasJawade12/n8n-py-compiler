//! Phase 7: generated code under validation cannot reach the network, start processes, use
//! unbounded memory, or write into the user's output directory.
use n8n2py::validate::{find_python, sandbox};
use std::time::Duration;

const PROBE: &str = r#"
import os, socket, subprocess, sys
results = {}
def attempt(name, f):
    try:
        f()
        results[name] = "allowed"
    except PermissionError as e:
        results[name] = "blocked" if "n8n2py sandbox" in str(e) else f"other: {e}"
    except MemoryError:
        results[name] = "blocked"
    except Exception as e:
        results[name] = f"other: {type(e).__name__}: {e}"
attempt("connect", lambda: socket.create_connection(("93.184.216.34", 80), timeout=2))
attempt("dns", lambda: socket.getaddrinfo("example.com", 80))
attempt("subprocess", lambda: subprocess.run(["cmd", "/c", "echo hi"]))
attempt("os_system", lambda: os.system("echo hi"))
attempt("memory", lambda: bytearray(3 << 30))
open("written.txt", "w").write("x")
print(results)
"#;

#[test]
fn sandbox_blocks_network_processes_memory_and_isolates_writes() {
    let Some((py, _)) = find_python() else {
        eprintln!("skipped: no Python");
        return;
    };
    let proj = std::env::temp_dir().join(format!("n8n2py-sbtest-{}", std::process::id()));
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join("probe.py"), PROBE).unwrap();
    let sb = sandbox::Sandbox::new(&proj).unwrap();
    let mut c = sb.python(&py);
    c.arg("probe.py");
    let o = sandbox::run(c, Duration::from_secs(60)).unwrap();
    for k in ["connect", "dns", "subprocess", "os_system", "memory"] {
        assert!(o.text.contains(&format!("'{k}': 'blocked'")), "{k} not blocked: {}", o.text);
    }
    assert!(sb.project.join("written.txt").exists(), "write should land in the working copy");
    assert!(!proj.join("written.txt").exists(), "generated code wrote into the real project directory");
    if cfg!(windows) {
        assert!(o.limited, "Job Object limits were not applied");
    }
    drop(sb);
    let _ = std::fs::remove_dir_all(&proj);
}

#[test]
fn sandbox_kills_runaway_code() {
    let Some((py, _)) = find_python() else { return };
    let proj = std::env::temp_dir().join(format!("n8n2py-sbloop-{}", std::process::id()));
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(proj.join("loop.py"), "while True:\n    pass\n").unwrap();
    let sb = sandbox::Sandbox::new(&proj).unwrap();
    let mut c = sb.python(&py);
    c.arg("loop.py");
    let o = sandbox::run(c, Duration::from_secs(2)).unwrap();
    assert!(o.timed_out && !o.ok);
    let _ = std::fs::remove_dir_all(&proj);
}
