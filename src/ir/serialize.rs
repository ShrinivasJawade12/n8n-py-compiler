//! IR (de)serialization with version migration and validation.
use super::migrations::{migrate, MigrationError};
use super::schema::IrWorkflow;
use super::validator::{validate, Violation};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Migration(#[from] MigrationError),
    #[error("IR failed validation: {0:?}")]
    Invalid(Vec<Violation>),
}

pub fn to_json(ir: &IrWorkflow) -> String {
    serde_json::to_string_pretty(ir).expect("IR is always serializable")
}

pub fn from_json(s: &str) -> Result<IrWorkflow, LoadError> {
    let doc = migrate(serde_json::from_str(s)?)?;
    let ir: IrWorkflow = serde_json::from_value(doc)?;
    let v = validate(&ir);
    if v.is_empty() {
        Ok(ir)
    } else {
        Err(LoadError::Invalid(v))
    }
}
