//! Dependency analysis: target packages, external integrations, hosts, credentials,
//! secrets, environment and implicit (expression-only) node dependencies.
use super::dataflow::DataFlow;
use crate::ir::{IrTplPart, IrValue, IrWorkflow, NodeKind};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Deps {
    /// Capabilities required by the operations used (mapped to packages by each backend).
    pub capabilities: BTreeSet<String>,
    pub integrations: BTreeSet<String>,
    pub external_hosts: BTreeSet<String>,
    pub credentials: Vec<String>,
    pub secrets: Vec<String>,
    pub env_vars: BTreeSet<String>,
    pub unsupported: Vec<String>,
    /// Node → nodes it reads via expressions without being connected downstream of them directly.
    pub implicit: BTreeMap<String, BTreeSet<String>>,
}

pub fn capability(op: &str) -> Option<&'static str> {
    Some(match op {
        "trigger.webhook" | "integration.respond_to_webhook" => "http_server",
        "trigger.schedule" => "scheduler",
        "http.request" | "integration.slack" | "integration.google_sheets" => "http_client",
        "integration.postgres" => "postgres",
        "integration.mysql" => "mysql",
        "integration.email_send" => "smtp",
        "data.code" => "js_translation",
        _ => return None,
    })
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

pub fn analyze(ir: &IrWorkflow, df: &DataFlow) -> Deps {
    let mut d = Deps {
        credentials: ir.credentials.iter().map(|c| c.key.clone()).collect(),
        secrets: ir.secrets.iter().map(|s| s.key.clone()).collect(),
        ..Default::default()
    };
    for n in &ir.nodes {
        if let Some(c) = capability(&n.op) {
            d.capabilities.insert(c.into());
        }
        if n.kind == NodeKind::Integration {
            d.integrations.insert(n.op.clone());
        }
        if n.kind == NodeKind::Unsupported {
            d.unsupported.push(n.id.clone());
        }
        if n.op == "http.request" {
            let url = match n.param("url") {
                Some(IrValue::Const { v }) => v.as_str().map(String::from),
                Some(IrValue::Template { parts, .. }) => match parts.first() {
                    Some(IrTplPart::Lit { v }) => Some(v.clone()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(h) = url.as_deref().and_then(host_of) {
                d.external_hosts.insert(h);
            }
        }
        if let Some(f) = df.nodes.get(&n.id) {
            d.env_vars.extend(f.env_vars.iter().cloned());
            let direct: BTreeSet<&str> = ir.edges.iter().filter(|e| e.dst == n.id).map(|e| e.src.as_str()).collect();
            let implicit: BTreeSet<String> = f.node_refs.iter().filter(|r| !direct.contains(r.as_str())).cloned().collect();
            if !implicit.is_empty() {
                d.implicit.insert(n.id.clone(), implicit);
            }
        }
    }
    d
}

#[cfg(test)]
mod tests {
    #[test]
    fn hosts() {
        assert_eq!(super::host_of("https://user:pw@API.x.com:8443/a?b").as_deref(), Some("api.x.com"));
        assert_eq!(super::host_of("not a url"), None);
    }
}
