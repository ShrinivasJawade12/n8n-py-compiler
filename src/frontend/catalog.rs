//! Known n8n node types and the version ranges the compiler intends to support.
//! The authoritative list of *implemented* converters lives in the backend registry
//! (Phase 5); this catalog drives frontend compatibility diagnostics.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// In the priority converter set.
    Planned,
    /// Recognised integration, converter scheduled after the priority set.
    Later,
}

pub struct NodeSpec {
    pub short_type: &'static str,
    pub min_version: f64,
    pub max_version: f64,
    pub support: Support,
    pub loop_capable: bool,
}

const fn s(short_type: &'static str, min_version: f64, max_version: f64, support: Support) -> NodeSpec {
    NodeSpec { short_type, min_version, max_version, support, loop_capable: false }
}

pub static CATALOG: &[NodeSpec] = &[
    s("manualTrigger", 1.0, 1.0, Support::Planned),
    s("webhook", 1.0, 2.0, Support::Planned),
    s("scheduleTrigger", 1.0, 1.2, Support::Planned),
    s("httpRequest", 1.0, 4.2, Support::Planned),
    s("if", 1.0, 2.2, Support::Planned),
    s("switch", 1.0, 3.2, Support::Planned),
    s("set", 1.0, 3.4, Support::Planned),
    s("code", 1.0, 2.0, Support::Planned),
    s("merge", 1.0, 3.1, Support::Planned),
    s("stopAndError", 1.0, 1.0, Support::Planned),
    NodeSpec { short_type: "splitInBatches", min_version: 1.0, max_version: 3.0, support: Support::Planned, loop_capable: true },
    s("splitOut", 1.0, 1.0, Support::Planned),
    s("filter", 1.0, 2.2, Support::Planned),
    s("wait", 1.0, 1.1, Support::Planned),
    s("noOp", 1.0, 1.0, Support::Planned),
    s("respondToWebhook", 1.0, 1.1, Support::Later),
    s("postgres", 1.0, 2.5, Support::Later),
    s("mySql", 1.0, 2.4, Support::Later),
    s("slack", 1.0, 2.3, Support::Later),
    s("emailSend", 1.0, 2.1, Support::Later),
    s("googleSheets", 1.0, 4.5, Support::Later),
];

pub fn lookup(node_type: &str) -> Option<&'static NodeSpec> {
    let (pkg, short) = node_type.rsplit_once('.').unwrap_or(("", node_type));
    if !pkg.is_empty() && pkg != "n8n-nodes-base" {
        return None;
    }
    CATALOG.iter().find(|s| s.short_type == short)
}
