//! Mutation stress test: feeds mutated fixtures and expressions through every stage, reports panics.
use std::panic;

fn rng(s: &mut u64) -> u64 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    *s
}

fn run_all(src: &str) {
    if let Ok((mut ir, v)) = n8n2py::ir::compile_to_ir(src) {
        let _ = n8n2py::analysis::run(&ir);
        if v.is_empty() {
            n8n2py::optimize::optimize(&mut ir, &n8n2py::optimize::OptOptions::on());
            let g = n8n2py::backend::generate(&ir, &n8n2py::backend::BackendOptions { allow_stubs: true, ..Default::default() });
            assert!(g.files.contains_key("workflow/graph.py"));
            let _ = n8n2py::analysis::run(&ir);
            let j = n8n2py::ir::serialize::to_json(&ir);
            if let Err(e) = n8n2py::ir::serialize::from_json(&j) {
                println!("ROUNDTRIP FAIL: {e}");
            }
        }
    }
}

fn main() {
    panic::set_hook(Box::new(|_| {}));
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/workflows");
    let fixtures: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    let alphabet: Vec<char> = "{}[]()\"'`$.,:;?!=<>+-*/%&|\\ 0123456789eE_xaZé€😀\n{{}}".chars().collect();
    let mut seed = 0x9E3779B97F4A7C15u64;
    let mut panics = 0;
    for i in 0..20000 {
        let base = &fixtures[i % fixtures.len()];
        let mut chars: Vec<char> = base.chars().collect();
        for _ in 0..(1 + rng(&mut seed) % 4) {
            let p = (rng(&mut seed) as usize) % chars.len();
            match rng(&mut seed) % 3 {
                0 => {
                    chars[p] = alphabet[(rng(&mut seed) as usize) % alphabet.len()];
                }
                1 => {
                    chars.insert(p, alphabet[(rng(&mut seed) as usize) % alphabet.len()]);
                }
                _ => {
                    chars.remove(p);
                }
            }
        }
        let s: String = chars.into_iter().collect();
        if panic::catch_unwind(|| run_all(&s)).is_err() {
            panics += 1;
            if panics <= 5 {
                let _ = panic::take_hook();
                let r = panic::catch_unwind(|| run_all(&s));
                panic::set_hook(Box::new(|_| {}));
                std::fs::write(format!("{}/target/stress_panic_{panics}.json", env!("CARGO_MANIFEST_DIR")), &s).unwrap();
                println!("PANIC #{panics} saved ({:?})", r.is_err());
            }
        }
    }
    // Expression stress
    for i in 0..30000u64 {
        let len = 1 + (rng(&mut seed) % 24) as usize;
        let e: String = (0..len).map(|_| alphabet[(rng(&mut seed) as usize) % alphabet.len()]).collect();
        let src = format!("={{{{ {e} }}}}");
        let wf = serde_json::json!({"nodes":[{"name":"T","type":"n8n-nodes-base.manualTrigger","typeVersion":1},
          {"name":"S","type":"n8n-nodes-base.set","typeVersion":3.4,"parameters":{"v": src}}],
          "connections":{"T":{"main":[[{"node":"S","type":"main","index":0}]]}}})
        .to_string();
        if panic::catch_unwind(|| run_all(&wf)).is_err() {
            panics += 1;
            println!("EXPR PANIC {i}: {e:?}");
            if panics > 15 {
                break;
            }
        }
    }
    println!("done, panics={panics}");
}
