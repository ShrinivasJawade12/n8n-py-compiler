//! n8n2py: deterministic n8n workflow -> Python project compiler. No AI.
pub mod analysis;
pub mod backend;
pub mod diagnostics;
pub mod frontend;
pub mod ir;
pub mod jsxlate;
pub mod optimize;
pub mod pipeline;
pub mod repair;
pub mod repograph;
pub mod server;
pub mod validate;
pub mod zipout;

/// IR schema version. 1.1 added `shared_exprs`, `optimizations`; 1.2 added `requirements`
/// (all backward compatible).
pub const IR_VERSION: &str = "1.3.0";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
