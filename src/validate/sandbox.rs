//! Isolated execution of generated code during validation.
//!
//! Layers, from outermost:
//! 1. **Working copy** – the project is copied to a fresh temporary directory; generated code
//!    never runs inside (and cannot modify) the user's output directory. The copy is deleted
//!    afterwards.
//! 2. **Scrubbed environment** – only OS essentials are inherited (no secrets, no `PYTHON*`).
//! 3. **In-process guard** – a `sitecustomize` module loaded before any generated code blocks
//!    non-loopback network connections, DNS lookups of non-loopback names, and starting
//!    processes (`subprocess`, `os.system`, `os.exec*`, `os.spawn*`, `os.startfile`).
//! 4. **OS limits (Windows)** – the child runs in a Job Object: 1 GiB memory per process,
//!    at most 4 processes, killed when the job closes or on an unhandled exception.
//! 5. **Wall-clock limit** – the process tree is killed when the time limit expires.
//!
//! On non-Windows hosts layer 4 is not applied (reported in the check detail).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Environment variables passed through to child processes (everything else is dropped).
const KEEP_ENV: &[&str] =
    &["PATH", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "TEMP", "TMP", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "PATHEXT", "COMSPEC"];

pub const MEMORY_LIMIT_BYTES: usize = 1 << 30;
pub const PROCESS_LIMIT: u32 = 4;

const GUARD: &str = r#""""n8n2py validation sandbox guard (loaded before any generated code)."""
import os
import socket
import subprocess

_LOOPBACK = {"127.0.0.1", "::1", "localhost", "0.0.0.0"}


def _host(address):
    return address[0] if isinstance(address, tuple) else address


def _blocked(what):
    raise PermissionError(f"n8n2py sandbox: {what} is blocked during validation")


_connect = socket.socket.connect
_connect_ex = socket.socket.connect_ex
_getaddrinfo = socket.getaddrinfo


def _guard_connect(self, address):
    if _host(address) in _LOOPBACK or self.family == getattr(socket, "AF_UNIX", None):
        return _connect(self, address)
    _blocked(f"network access to {_host(address)!r}")


def _guard_connect_ex(self, address):
    if _host(address) in _LOOPBACK or self.family == getattr(socket, "AF_UNIX", None):
        return _connect_ex(self, address)
    _blocked(f"network access to {_host(address)!r}")


def _guard_getaddrinfo(host, *args, **kwargs):
    if host is None or host in _LOOPBACK:
        return _getaddrinfo(host, *args, **kwargs)
    _blocked(f"DNS lookup of {host!r}")


socket.socket.connect = _guard_connect
socket.socket.connect_ex = _guard_connect_ex
socket.getaddrinfo = _guard_getaddrinfo


class _NoPopen:
    def __init__(self, *args, **kwargs):
        _blocked("starting a process")


subprocess.Popen = _NoPopen
for _name in ("system", "popen", "startfile", "execv", "execve", "execl", "execle", "execlp", "execlpe", "execvp", "execvpe",
              "spawnl", "spawnle", "spawnv", "spawnve", "posix_spawn", "posix_spawnp", "fork", "forkpty"):
    if hasattr(os, _name):
        setattr(os, _name, lambda *a, _n=_name, **k: _blocked(f"os.{_n}"))
"#;

/// A temporary working copy of a generated project plus the guard module.
pub struct Sandbox {
    pub root: PathBuf,
    pub project: PathBuf,
    guard: PathBuf,
}

impl Sandbox {
    pub fn new(project: &Path) -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let root = std::env::temp_dir().join(format!("n8n2py-sandbox-{}-{nanos}", std::process::id()));
        let copy = root.join("project");
        let guard = root.join("guard");
        std::fs::create_dir_all(&guard)?;
        copy_dir(project, &copy)?;
        std::fs::write(guard.join("sitecustomize.py"), GUARD)?;
        Ok(Self { root, project: copy, guard })
    }

    /// A Python command running in the working copy with the guard active.
    pub fn python(&self, python: &str) -> Command {
        let mut c = base_command(python, &self.project);
        c.env("PYTHONPATH", &self.guard);
        c
    }

    /// A non-Python tool (e.g. ruff) run on the working copy; it does not execute the code.
    pub fn tool(&self, program: &str) -> Command {
        base_command(program, &self.project)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let ty = e.file_type()?;
        let dst = to.join(e.file_name());
        if ty.is_dir() {
            copy_dir(&e.path(), &dst)?;
        } else if ty.is_file() {
            std::fs::copy(e.path(), dst)?;
        }
        // Symlinks are not followed: generated projects never contain them.
    }
    Ok(())
}

pub fn base_command(program: &str, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for k in KEEP_ENV {
        if let Ok(v) = std::env::var(k) {
            c.env(k, v);
        }
    }
    c.env("PYTHONDONTWRITEBYTECODE", "1").env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8").env("NO_COLOR", "1");
    c
}

pub struct Output {
    pub ok: bool,
    pub timed_out: bool,
    pub text: String,
    /// Whether OS resource limits were applied to the process.
    pub limited: bool,
}

/// Run with a wall-clock limit (and OS limits where available); the child is killed when it
/// expires.
pub fn run(mut cmd: Command, limit: Duration) -> std::io::Result<Output> {
    let mut child = cmd.spawn()?;
    let job = os_limits::apply(&child);
    let start = Instant::now();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = std::io::Read::read_to_string(o, &mut s);
        }
        s
    });
    let err_t = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = std::io::Read::read_to_string(e, &mut s);
        }
        s
    });
    let (ok, timed_out) = wait(&mut child, start, limit)?;
    let limited = job.is_some();
    drop(job); // closing the job kills anything still running in it
    let text = format!("{}{}", out_t.join().unwrap_or_default(), err_t.join().unwrap_or_default());
    Ok(Output { ok, timed_out, text, limited })
}

fn wait(child: &mut Child, start: Instant, limit: Duration) -> std::io::Result<(bool, bool)> {
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok((st.success(), false));
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Ok((false, true));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(windows)]
mod os_limits {
    use super::{MEMORY_LIMIT_BYTES, PROCESS_LIMIT};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };

    pub struct Job(HANDLE);

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreateJobObjectW and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Put the child in a Job Object with memory/process limits. The child has already
    /// started; the window before assignment is the process start-up only.
    pub fn apply(child: &Child) -> Option<Job> {
        // SAFETY: plain Win32 calls with valid arguments; every handle is owned by `Job`.
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let job = Job(h);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            info.BasicLimitInformation.ActiveProcessLimit = PROCESS_LIMIT;
            info.ProcessMemoryLimit = MEMORY_LIMIT_BYTES;
            let ok = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 || AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) == 0 {
                return None;
            }
            Some(job)
        }
    }
}

#[cfg(not(windows))]
mod os_limits {
    pub struct Job;
    pub fn apply(_child: &std::process::Child) -> Option<Job> {
        None
    }
}
