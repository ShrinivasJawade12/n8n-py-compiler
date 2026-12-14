//! Compiler analysis passes over the IR: control flow, data flow, types, dependencies.
pub mod cfg;
pub mod conditions;
pub mod dataflow;
pub mod deps;
pub mod flow;
pub mod items;
pub mod types;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    pub cfg: cfg::CfgReport,
    pub flow: flow::FlowReport,
    pub items: items::ItemReport,
    pub dataflow: dataflow::DataFlow,
    pub types: types::TypeReport,
    pub deps: deps::Deps,
}

pub fn run(ir: &crate::ir::IrWorkflow) -> Analysis {
    let c = cfg::Cfg::build(ir);
    let df = dataflow::analyze(ir);
    Analysis {
        cfg: c.report(ir),
        flow: flow::analyze(ir, &c),
        items: items::analyze(ir),
        types: types::analyze(ir, &df),
        deps: deps::analyze(ir, &df),
        dataflow: df,
    }
}

impl Analysis {
    /// All analysis diagnostics, for reports.
    pub fn diagnostics(&self) -> Vec<&crate::ir::IrDiagnostic> {
        self.flow.diagnostics.iter().chain(&self.items.diagnostics).chain(&self.types.diagnostics).collect()
    }
}
