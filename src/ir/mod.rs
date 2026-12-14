//! Intermediate representation: schema, builder, validator, serialization, versioning.
pub mod builder;
pub mod migrations;
pub mod schema;
pub mod serialize;
pub mod validator;

pub use schema::*;

/// Frontend + IR build + validation in one call.
pub fn compile_to_ir(src: &str) -> Result<(IrWorkflow, Vec<validator::Violation>), crate::frontend::ParseFailure> {
    let fe = crate::frontend::run(src)?;
    let ir = builder::build(&fe, src);
    let violations = validator::validate(&ir);
    Ok((ir, violations))
}
