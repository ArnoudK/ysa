mod allocation;
mod assertion;
mod atomic;
mod calls;
mod casts;
mod gc_threads;
mod locals;
mod protocol;
mod rvalue;
mod slices;
mod value_types;
mod variant;

pub(crate) use allocation::display_type;
pub(crate) use locals::{local_value, local_value_mut, set_local_value};
use rvalue::eval_rvalue;
pub(crate) use slices::eval_operand;
use slices::runtime_value_matches_constant;
use value_types::runtime_effective_type;
use ysa_mir::{
    BasicBlockId, FunctionId, FunctionLiveness, LocalId, MirFunction, MirModule, Statement,
    Terminator,
};
use ysa_sema::ModuleKey;

use crate::{
    heap::{RuntimeLocals, RuntimeState},
    place::{AssignContext, assign_place, coerce_runtime_value, statement_span},
    types::{RuntimeError, RuntimeValue},
};

fn aggregate_shape<'a>(
    module: &'a MirModule,
    aggregate: &ysa_sema::AggregateType,
) -> Option<&'a ysa_mir::MirStruct> {
    module.structs.get_aggregate(aggregate)
}

/// Validates and executes the module's `main` procedure.
///
/// # Errors
///
/// Returns a source-located error for invalid MIR, a missing entry point, or a runtime trap.
pub fn run_main(module: &MirModule) -> Result<RuntimeValue, RuntimeError> {
    ysa_mir::validate_mir(module).map_err(|error| {
        RuntimeError::message(error.to_string(), error.source_path.clone(), error.span)
    })?;
    let (function_index, _) = module
        .functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == "main")
        .ok_or_else(|| {
            RuntimeError::message(
                "no `main` procedure found",
                module.source_path.clone(),
                None,
            )
        })?;

    let function_index = u32::try_from(function_index).map_err(|_| {
        RuntimeError::message(
            "runtime function index exceeds the supported u32 space",
            module.source_path.clone(),
            None,
        )
    })?;
    let liveness = module
        .functions
        .iter()
        .map(FunctionLiveness::analyze)
        .collect();
    let mut state = RuntimeState::new(liveness);
    execute_function(module, FunctionId(function_index), Vec::new(), &mut state)
}

#[expect(
    clippy::too_many_lines,
    reason = "statement and terminator interpretation are enumerated inline"
)]
fn execute_function(
    module: &MirModule,
    function_id: FunctionId,
    args: Vec<RuntimeValue>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let function = module.function(function_id).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime function `{function_id:?}` not found"),
            module.source_path.clone(),
            None,
        )
    })?;
    let function_source_path = match &function.canonical_path.module {
        ModuleKey::SourcePath(path) => Some(path.as_ref()),
        ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => module.source_path.as_deref(),
    };
    let locals = initialize_function_locals(module, function, args)?;
    let frame = state.push_frame(locals, function.gc_enabled, function_id)?;
    let mut current = BasicBlockId(0);

    let result = loop {
        let block = function.blocks.get(current.0 as usize).ok_or_else(|| {
            RuntimeError::message(
                format!("runtime basic block `{}` not found", current.0),
                module.source_path.clone(),
                None,
            )
        })?;
        for (statement_index, statement) in block.statements.iter().enumerate() {
            state.set_statement_liveness(frame, current.0 as usize, statement_index)?;
            if let Some(frame) = state.frame_mut(frame) {
                frame.current_span = Some(statement_span(statement));
            }
            match statement {
                Statement::Assign { target, value, .. } => {
                    let local = &function.locals[target.local.0 as usize];
                    // Only unprojected targets take the local's own type as
                    // the evaluation hint; projected member writes coerce
                    // against their member type inside `assign_place`.
                    let expected_ty = if target.projections.is_empty() {
                        Some(&local.ty)
                    } else {
                        None
                    };

                    let value = eval_rvalue(
                        module,
                        function_source_path,
                        value,
                        frame,
                        expected_ty,
                        state,
                    )?;
                    assign_place(
                        module,
                        target,
                        value,
                        frame,
                        state,
                        AssignContext {
                            root_ty: local.ty.clone(),
                            source_path: module.source_path.clone(),
                            span: Some(statement_span(statement)),
                        },
                    )?;
                }
                Statement::Eval { value, .. } => {
                    let _ = eval_rvalue(module, function_source_path, value, frame, None, state)?;
                }
                Statement::Asm { source, .. } => {
                    return Err(RuntimeError::message(
                        "@asm cannot run in the MIR runtime; build natively instead",
                        module.source_path.clone(),
                        Some(source.span),
                    ));
                }
            }
        }

        state.set_terminator_liveness(frame, current.0 as usize)?;
        match &block.terminator {
            Terminator::Unreachable { source } => {
                break Err(RuntimeError::message(
                    "semantically unreachable match path reached at runtime",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            }
            Terminator::Return {
                value: Some(value),
                source,
            } => {
                let value = eval_operand(module, value, frame, state)?;
                let value = coerce_runtime_value(
                    value,
                    &function.return_type,
                    module.source_path.clone(),
                    source.map(|source| source.span),
                )?;
                break Ok(value);
            }
            Terminator::Return { value: None, .. } => break Ok(RuntimeValue::Unit),
            Terminator::Goto { target } => current = *target,
            Terminator::Switch {
                source,
                discr,
                arms,
                otherwise,
            } => {
                let discr = eval_operand(module, discr, frame, state)?;
                if let Some((_, target)) = arms
                    .iter()
                    .find(|(pattern, _)| runtime_value_matches_constant(&discr, pattern))
                {
                    current = *target;
                } else if let Some(target) = otherwise {
                    current = *target;
                } else {
                    break Err(RuntimeError::message(
                        "non-exhaustive match reached at runtime",
                        module.source_path.clone(),
                        Some(source.span),
                    ));
                }
            }
        }
    };
    if let Some(frame) = state.pop_frame(frame) {
        for allocation in frame.allocations {
            state.heap.free_allocation(allocation);
        }
    }
    result
}

fn initialize_function_locals(
    module: &MirModule,
    function: &MirFunction,
    args: Vec<RuntimeValue>,
) -> Result<RuntimeLocals, RuntimeError> {
    if function.locals.len() < args.len() {
        return Err(RuntimeError::message(
            format!(
                "runtime call passed {} args to function with {} locals",
                args.len(),
                function.locals.len()
            ),
            module.source_path.clone(),
            None,
        ));
    }
    let mut locals = vec![None; function.locals.len()];
    for (index, value) in args.into_iter().enumerate() {
        let local = &function.locals[index];
        let value = coerce_runtime_value(value, &local.ty, module.source_path.clone(), None)?;
        let local_id = u32::try_from(index).map_err(|_| {
            RuntimeError::message(
                "runtime local identifier exceeds the u32 identifier space",
                module.source_path.clone(),
                None,
            )
        })?;
        set_local_value(
            &mut locals,
            LocalId(local_id),
            value,
            module.source_path.clone(),
            None,
        )?;
    }
    Ok(locals)
}
