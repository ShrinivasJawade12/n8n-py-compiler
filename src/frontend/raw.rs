//! Raw serde model of an n8n workflow export. Tolerant: unknown fields are ignored.
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// Connection kind (`main`, `ai_tool`, ...) → output index → targets (`null` = unconnected output).
pub type RawNodeOutputs = BTreeMap<String, Vec<Option<Vec<RawConnTarget>>>>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawWorkflow {
    #[serde(default)]
    pub id: Option<Value>,
    #[serde(default)]
    pub name: Option<String>,
    pub nodes: Vec<RawNode>,
    #[serde(default)]
    pub connections: BTreeMap<String, RawNodeOutputs>,
    #[serde(default)]
    pub settings: Option<Value>,
    #[serde(default)]
    pub pin_data: Option<BTreeMap<String, Vec<Value>>>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawNode {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub node_type: String,
    #[serde(default = "one")]
    pub type_version: f64,
    #[serde(default)]
    pub position: Option<Vec<f64>>,
    #[serde(default)]
    pub parameters: Option<Value>,
    #[serde(default)]
    pub credentials: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    pub disabled: Option<bool>,
    #[serde(default)]
    pub on_error: Option<String>,
    #[serde(default)]
    pub continue_on_fail: Option<bool>,
    #[serde(default)]
    pub retry_on_fail: Option<bool>,
    #[serde(default)]
    pub max_tries: Option<u32>,
    #[serde(default)]
    pub wait_between_tries: Option<u64>,
    #[serde(default)]
    pub always_output_data: Option<bool>,
    #[serde(default)]
    pub execute_once: Option<bool>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub webhook_id: Option<String>,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Deserialize)]
pub struct RawConnTarget {
    pub node: String,
    #[serde(rename = "type", default = "main")]
    pub kind: String,
    #[serde(default)]
    pub index: usize,
}

fn main() -> String {
    "main".into()
}

/// Accepts a workflow object, a one-element array, or `{ "data": {...} }` wrappers.
pub fn parse_raw(src: &str) -> Result<RawWorkflow, serde_json::Error> {
    let mut v: Value = serde_json::from_str(src)?;
    if let Value::Array(a) = &mut v {
        if a.len() == 1 {
            v = a.remove(0);
        }
    }
    if v.get("nodes").is_none() {
        if let Some(d) = v.get("data").cloned() {
            v = d;
        }
    }
    serde_json::from_value(v)
}
