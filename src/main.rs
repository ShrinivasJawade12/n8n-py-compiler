use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "n8n2py", version, about = "Compile an n8n workflow into a Python project")]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Compile a workflow JSON into a Python project
    Compile {
        workflow: String,
        #[arg(short, long)]
        out: String,
        /// Disable optimization passes
        #[arg(long)]
        no_opt: bool,
        /// Skip one optimization pass by name (repeatable)
        #[arg(long = "skip-pass")]
        skip_pass: Vec<String>,
        /// Do not parse, import or test the generated project
        #[arg(long)]
        no_validate: bool,
        /// Generate NotImplementedError stubs for unsupported nodes instead of failing
        #[arg(long)]
        allow_stubs: bool,
        /// Maximum rule-based repair attempts after a failed validation (0 = off)
        #[arg(long, default_value_t = 2)]
        max_repairs: usize,
    },
    /// Run the frontend and print diagnostics (and a structure summary)
    Analyze {
        workflow: String,
        /// Emit machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Build and validate the intermediate representation; print or write it as JSON
    Ir {
        workflow: String,
        /// Write IR JSON to this file instead of stdout
        #[arg(short, long)]
        out: Option<String>,
        /// Disable optimization passes
        #[arg(long)]
        no_opt: bool,
        /// Skip one optimization pass by name (repeatable)
        #[arg(long = "skip-pass")]
        skip_pass: Vec<String>,
    },
    /// List the n8n node types and versions this compiler converts (used by tools/n8n_sync.py)
    Coverage {
        /// Emit machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Draw every Python function in a folder as a flowchart and as blocks, beside its source,
    /// in one HTML page (nothing in the folder is run)
    Graph {
        folder: String,
        /// The HTML page to write
        #[arg(short, long, default_value = "code-graph.html")]
        out: String,
        /// Also write the graph as JSON to this file
        #[arg(long)]
        json: Option<String>,
    },
    /// Start the local web UI on 127.0.0.1 and open it in the browser
    Ui {
        /// Port to listen on (0 = any free port)
        #[arg(long, default_value_t = 8642)]
        port: u16,
        /// Do not open a browser
        #[arg(long)]
        no_browser: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Cmd::Ui { port: 8642, no_browser: false }) {
        Cmd::Analyze { workflow, json } => analyze(&workflow, json),
        Cmd::Ir { workflow, out, no_opt, skip_pass } => emit_ir(&workflow, out.as_deref(), no_opt, skip_pass),
        Cmd::Compile { workflow, out, no_opt, skip_pass, no_validate, allow_stubs, max_repairs } => {
            compile(&workflow, &out, no_opt, skip_pass, no_validate, allow_stubs, max_repairs)
        }
        Cmd::Ui { port, no_browser } => ui(port, no_browser),
        Cmd::Coverage { json } => coverage(json),
        Cmd::Graph { folder, out, json } => graph(&folder, &out, json.as_deref()),
    }
}

fn coverage(json: bool) -> ExitCode {
    let cov = n8n2py::backend::converters::coverage();
    if json {
        let doc = serde_json::json!({"n8n2py": n8n2py::VERSION, "ir": n8n2py::IR_VERSION, "nodes": cov});
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    } else {
        for c in &cov {
            match c.versions {
                Some((a, b)) => println!("{:<70} {a}-{b}", c.n8n_type),
                None => println!("{:<70} recognised, not converted", c.n8n_type),
            }
        }
    }
    ExitCode::SUCCESS
}

fn ui(port: u16, no_browser: bool) -> ExitCode {
    let (listener, server) = match n8n2py::server::Server::bind(port).or_else(|_| n8n2py::server::Server::bind(0)) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error: cannot listen on 127.0.0.1: {e}");
            return ExitCode::from(1);
        }
    };
    let url = format!("http://127.0.0.1:{}/", server.port());
    println!("n8n2py {} UI: {url}  (Ctrl+C to stop)", n8n2py::VERSION);
    if !no_browser {
        #[cfg(windows)]
        let r = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &url]).spawn();
        #[cfg(target_os = "macos")]
        let r = std::process::Command::new("open").arg(&url).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let r = std::process::Command::new("xdg-open").arg(&url).spawn();
        if r.is_err() {
            println!("open {url} in your browser");
        }
    }
    // Job folders live under the OS temp directory (n8n2py-ui-<pid>).
    server.serve(&listener);
    ExitCode::SUCCESS
}

fn graph(folder: &str, out: &str, json_out: Option<&str>) -> ExitCode {
    let g = match n8n2py::repograph::repo_graph(std::path::Path::new(folder)) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if let Some(j) = json_out {
        if let Err(e) = std::fs::write(j, serde_json::to_string_pretty(&g).unwrap_or_default()) {
            eprintln!("error: cannot write {j}: {e}");
            return ExitCode::from(1);
        }
    }
    if let Err(e) = std::fs::write(out, n8n2py::repograph::repo_page(&g)) {
        eprintln!("error: cannot write {out}: {e}");
        return ExitCode::from(1);
    }
    let c = &g["counts"];
    println!("{} functions in {} Python files -> {out}{}", c["functions"], c["files"], if g["truncated"] == true { " (limit reached)" } else { "" });
    ExitCode::SUCCESS
}

fn analyze(path: &str, json: bool) -> ExitCode {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let out = match n8n2py::frontend::run(&src) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let wf = &out.workflow;
    if json {
        let v = serde_json::json!({
            "workflow": wf,
            "symbols": out.symbols,
            "diagnostics": out.diagnostics,
        });
        println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    } else {
        println!(
            "workflow '{}': {} nodes, {} connections, {} trigger(s)",
            wf.name,
            wf.nodes.len(),
            wf.connections.len(),
            wf.triggers.len()
        );
        for n in &wf.nodes {
            let exprs = out.symbols.nodes.get(&n.name).map_or(0, |s| s.expressions.len());
            println!("  - {:<28} {} v{} ({} expr)", n.name, n.node_type, n.type_version, exprs);
        }
        if let Ok((ir, _)) = n8n2py::ir::compile_to_ir(&src) {
            let a = n8n2py::analysis::run(&ir);
            println!("schedule: {}", a.cfg.schedule.join(" → "));
            println!("paths: {}{}", a.cfg.paths.len(), if a.cfg.paths_truncated { " (truncated)" } else { "" });
            for l in &a.cfg.loops {
                println!("loop: {:?} headers {:?}", l.nodes, l.headers);
            }
            if !a.cfg.branch_points.is_empty() {
                println!("branch points: {:?}", a.cfg.branch_points);
            }
            if !a.cfg.merge_points.is_empty() {
                println!("merge points: {:?}", a.cfg.merge_points);
            }
            println!("capabilities: {:?}", a.deps.capabilities);
            if !a.deps.external_hosts.is_empty() {
                println!("external hosts: {:?}", a.deps.external_hosts);
            }
            if !a.deps.credentials.is_empty() {
                println!("credentials: {:?}", a.deps.credentials);
            }
            if !a.deps.implicit.is_empty() {
                println!("implicit data deps: {:?}", a.deps.implicit);
            }
            for b in &a.flow.branches {
                let outs: Vec<String> = b.outputs.iter().map(|o| format!("{}={:?}", o.label, o.status)).collect();
                println!("branch {}: {}", b.node, outs.join(", "));
            }
            for m in &a.flow.merges {
                println!("merge {}: mode {} inputs {:?}/{}", m.node, m.mode, m.connected_inputs, m.declared_inputs);
            }
            let modes: Vec<String> = a.items.modes.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
            println!("item modes: {}", modes.join(", "));
            for d in a.diagnostics() {
                println!("{:?}[{}] node '{}': {}", d.severity, d.code, d.node.as_deref().unwrap_or(""), d.message);
            }
        }
        if out.diagnostics.is_empty() {
            println!("no diagnostics");
        }
        for d in &out.diagnostics {
            println!("{d}");
        }
    }
    if n8n2py::diagnostics::has_errors(&out.diagnostics) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn emit_ir(path: &str, out: Option<&str>, no_opt: bool, skip: Vec<String>) -> ExitCode {
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let (mut ir, mut violations) = match n8n2py::ir::compile_to_ir(&src) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    if violations.is_empty() {
        let opts = n8n2py::optimize::OptOptions { enabled: !no_opt, skip: skip.into_iter().collect() };
        for r in n8n2py::optimize::optimize(&mut ir, &opts) {
            for c in &r.changes {
                eprintln!("opt[{}]: {c}", r.pass);
            }
            if let Some(why) = r.rolled_back {
                eprintln!("opt[{}]: rolled back: {why}", r.pass);
            }
        }
        violations = n8n2py::ir::validator::validate(&ir);
    }
    let text = n8n2py::ir::serialize::to_json(&ir);
    match out {
        Some(o) => {
            if let Err(e) = std::fs::write(o, &text) {
                eprintln!("error: cannot write {o}: {e}");
                return ExitCode::from(1);
            }
            eprintln!("IR v{} written to {o}: {} nodes, {} edges", ir.ir_version, ir.nodes.len(), ir.edges.len());
        }
        None => println!("{text}"),
    }
    for v in &violations {
        eprintln!("invalid[{}]: {}", v.rule, v.message);
    }
    if violations.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn compile(path: &str, out: &str, no_opt: bool, skip: Vec<String>, no_validate: bool, allow_stubs: bool, max_repairs: usize) -> ExitCode {
    use n8n2py::pipeline::{compile_to_dir, CompileOptions, MigrationStatus};
    let src = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::from(1);
        }
    };
    let opts = CompileOptions {
        opt: n8n2py::optimize::OptOptions { enabled: !no_opt, skip: skip.into_iter().collect() },
        backend: n8n2py::backend::BackendOptions { allow_stubs, ..Default::default() },
        validate: !no_validate,
        max_repairs,
    };
    let outcome = match compile_to_dir(&src, std::path::Path::new(out), &opts) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    let s = &outcome.report["summary"];
    println!("workflow : {}", outcome.ir.meta.name);
    println!(
        "nodes    : {} total, {} converted, {} partial, {} stub, {} unsupported",
        s["nodes"], s["converted"], s["partial"], s["stub"], s["unsupported"]
    );
    for n in &outcome.generated.nodes {
        for p in &n.problems {
            println!("  ! {} ({}): {p}", n.name, n.n8n_type);
        }
    }
    if let Some(checks) = outcome.report["validation"].as_array() {
        for c in checks {
            let detail = c["detail"].as_str().unwrap_or("").lines().last().unwrap_or("");
            println!("check    : {:<14} {:<10} {}", c["name"].as_str().unwrap_or(""), c["status"].as_str().unwrap_or(""), detail);
        }
    }
    if let Some(h) = outcome.report["correction_history"].as_array() {
        for a in h {
            println!(
                "repair   : #{} {} -> {} ({})",
                a["attempt"],
                a["rule"].as_str().unwrap_or(""),
                a["change"].as_str().unwrap_or(""),
                if a["resolved"] == true { "resolved the failure" } else { "did not resolve it" }
            );
        }
    }
    let status = serde_json::to_value(outcome.status).ok().and_then(|v| v.as_str().map(str::to_uppercase)).unwrap_or_default();
    println!("status   : {status}");
    println!("report   : {}", std::path::Path::new(out).join("migration_report.json").display());
    match outcome.status {
        MigrationStatus::Success | MigrationStatus::Unverified | MigrationStatus::Partial => ExitCode::SUCCESS,
        MigrationStatus::Failed => ExitCode::from(1),
        MigrationStatus::Blocked => {
            eprintln!("error: unsupported nodes; no project generated (use --allow-stubs to generate stubs)");
            ExitCode::from(3)
        }
    }
}
