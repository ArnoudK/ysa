//! Per-procedure lowering queries separated from program-wide dependencies.

use crate::{Db, SourceProgram, program_graph_query};
use std::sync::Arc;
use ysa_mir::{
    MirFunction, MirLowerError, MirLoweringContext, MirModule, MirProcedureInput,
    prepare_mir_lowering,
};

#[derive(PartialEq, Eq)]
struct LoweringPlan {
    context: Arc<MirLoweringContext>,
    inputs: Vec<MirProcedureInput>,
    global_asm: Vec<ysa_sema::GlobalAsmLine>,
}

#[salsa::tracked]
fn lowering_plan_query(
    db: &dyn Db,
    source: SourceProgram,
) -> Arc<Result<LoweringPlan, MirLowerError>> {
    let graph = program_graph_query(db, source);
    let Some(root) = graph.modules.iter().find(|module| module.source == source) else {
        return Arc::new(Err(MirLowerError {
            source_path: Some(source.path(db)),
            span: None,
            function: None,
            message: "program graph does not contain its root source".into(),
        }));
    };
    Arc::new(
        prepare_mir_lowering(
            &root.typed.module,
            graph
                .modules
                .iter()
                .filter(|module| module.source != source)
                .map(|module| &module.typed.module),
        )
        .map(|(context, inputs)| LoweringPlan {
            context: Arc::new(context),
            inputs,
            global_asm: root.typed.module.global_asm.clone(),
        }),
    )
}

#[salsa::tracked]
fn lowering_context_query(
    db: &dyn Db,
    source: SourceProgram,
) -> Result<Arc<MirLoweringContext>, MirLowerError> {
    lowering_plan_query(db, source)
        .as_ref()
        .as_ref()
        .map(|plan| Arc::clone(&plan.context))
        .map_err(Clone::clone)
}

#[salsa::tracked]
fn lowering_input_query(
    db: &dyn Db,
    source: SourceProgram,
    index: u32,
) -> Result<MirProcedureInput, MirLowerError> {
    let plan = lowering_plan_query(db, source);
    let plan = plan.as_ref().as_ref().map_err(Clone::clone)?;
    plan.inputs
        .get(index as usize)
        .cloned()
        .ok_or_else(|| MirLowerError {
            source_path: Some(source.path(db)),
            span: None,
            function: None,
            message: format!("procedure {index} does not exist in the MIR lowering plan"),
        })
}

#[salsa::tracked]
pub(super) fn lowered_procedure_query(
    db: &dyn Db,
    source: SourceProgram,
    index: u32,
) -> Arc<Result<MirFunction, MirLowerError>> {
    Arc::new((|| {
        let context = lowering_context_query(db, source)?;
        let input = lowering_input_query(db, source, index)?;
        context.lower_procedure(&input)
    })())
}

pub(super) fn lower_program(
    db: &dyn Db,
    source: SourceProgram,
) -> Result<MirModule, MirLowerError> {
    let plan = lowering_plan_query(db, source);
    let plan = plan.as_ref().as_ref().map_err(Clone::clone)?;
    let mut functions = Vec::with_capacity(plan.inputs.len());
    for index in 0..plan.inputs.len() {
        let function =
            lowered_procedure_query(db, source, crate::query_index(index, "MIR lowering input"));
        functions.push(function.as_ref().as_ref().map_err(Clone::clone)?.clone());
    }
    Ok(plan.context.assemble_module(functions, &plan.global_asm))
}
