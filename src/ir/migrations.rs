//! IR document versioning. Older IR documents are upgraded step by step to the current
//! version before deserialization; documents from a newer major version are rejected.
use serde_json::Value;

type Step = fn(Value) -> Value;

/// (from_major, step) — each step upgrades a document from `from_major` to `from_major + 1`.
/// IR 1 is the first version, so the table is empty; add steps here when the schema breaks.
const STEPS: &[(u64, Step)] = &[];

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum MigrationError {
    #[error("IR document has no valid 'ir_version'")]
    MissingVersion,
    #[error("IR version {found} is newer than supported {supported}")]
    TooNew { found: String, supported: String },
    #[error("no migration path from IR major version {0}")]
    NoPath(u64),
}

pub fn major_of(v: &str) -> Option<u64> {
    v.split('.').next()?.parse().ok()
}

pub fn migrate(mut doc: Value) -> Result<Value, MigrationError> {
    let found = doc.get("ir_version").and_then(|v| v.as_str()).ok_or(MigrationError::MissingVersion)?.to_string();
    let mut major = major_of(&found).ok_or(MigrationError::MissingVersion)?;
    let current = major_of(crate::IR_VERSION).unwrap_or(1);
    if major > current {
        return Err(MigrationError::TooNew { found, supported: crate::IR_VERSION.into() });
    }
    while major < current {
        let step = STEPS.iter().find(|(m, _)| *m == major).ok_or(MigrationError::NoPath(major))?.1;
        doc = step(doc);
        major += 1;
    }
    doc["ir_version"] = Value::String(crate::IR_VERSION.into());
    Ok(doc)
}
