mod assertion;
mod atomic;
mod calls;
mod casts;
mod gc_threads;
mod locals;
mod memory;
mod protocol;
mod rvalue;
mod slices;
mod value_types;
mod variant;

pub(crate) use locals::{local_value, local_value_mut, set_local_value};
pub(crate) use memory::display_type;
use rvalue::eval_rvalue;
pub(crate) use slices::eval_operand;
use slices::runtime_value_matches_constant;
use value_types::runtime_effective_type;
use ysa_mir::{BasicBlockId, FunctionId, LocalId, MirFunction, MirModule, Statement, Terminator};

use crate::{
    place::{AssignContext, assign_place, coerce_runtime_value, statement_span},
    state::{RuntimeLocals, RuntimeState},
    types::{RuntimeConfig, RuntimeError, RuntimeValue},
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
    run_main_with_config(module, RuntimeConfig::default())
}

/// Executes the root procedure with explicit interpreter limits.
///
/// # Errors
/// Returns a located error for invalid MIR, invalid limits, or exhausted execution limits.
pub fn run_main_with_config(
    module: &MirModule,
    config: RuntimeConfig,
) -> Result<RuntimeValue, RuntimeError> {
    if !(1..=64).contains(&config.max_call_depth) || config.max_steps == 0 {
        return Err(RuntimeError::message(
            "interpreter limits require a call depth from 1 through 64 and a positive step budget",
            module.source_path.clone(),
            None,
        ));
    }
    ysa_mir::validate_mir(module).map_err(|error| {
        RuntimeError::message(error.to_string(), error.source_path.clone(), error.span)
    })?;
    let root_path = module.source_path.as_deref().ok_or_else(|| {
        RuntimeError::message("interpreter entry requires a root source path", None, None)
    })?;
    let (function_index, _) = module
        .functions
        .iter()
        .enumerate()
        .find(|(_, function)| {
            matches!(&function.canonical_path.module,
                ysa_sema::ModuleKey::SourcePath(path) if path.as_ref() == root_path)
                && function.canonical_path.segments.len() == 1
                && function.canonical_path.segments[0].as_ref() == "main"
                && function.canonical_path.instantiation.is_none()
        })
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
    let mut state = RuntimeState::new(config);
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
    let function_source_path = function.source_path();
    if state.frames().len() >= state.config.max_call_depth {
        let caller = state.frames().last();
        let path = caller
            .and_then(|frame| module.function(frame.function))
            .and_then(MirFunction::source_path);
        return Err(RuntimeError::message(
            "interpreter call-depth limit exceeded",
            path.map(str::to_owned),
            caller.and_then(|frame| frame.current_span),
        ));
    }
    let locals = initialize_function_locals(function, args)?;
    let frame = state.push_frame(locals, function_id)?;
    let mut current = BasicBlockId(0);

    let result = (|| {
        loop {
            let block = function.blocks.get(current.0 as usize).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime basic block `{}` not found", current.0),
                    function_source_path.map(str::to_owned),
                    None,
                )
            })?;
            for statement in &block.statements {
                state.step(function_source_path, Some(statement_span(statement)))?;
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
                                source_path: function_source_path.map(str::to_owned),
                                span: Some(statement_span(statement)),
                            },
                        )?;
                    }
                    Statement::Eval { value, .. } => {
                        let _ =
                            eval_rvalue(module, function_source_path, value, frame, None, state)?;
                    }
                    Statement::Asm { source, .. } => {
                        return Err(RuntimeError::message(
                            "@asm cannot run in the MIR runtime; build natively instead",
                            function_source_path.map(str::to_owned),
                            Some(source.span),
                        ));
                    }
                }
            }

            let span = match &block.terminator {
                Terminator::Return { source, .. } => source.map(|source| source.span),
                Terminator::Switch { source, .. }
                | Terminator::Goto { source, .. }
                | Terminator::Unreachable { source }
                | Terminator::NoArmMatched { source } => Some(source.span),
            };
            state.step(function_source_path, span)?;
            if let Some(current_frame) = state.frame_mut(frame) {
                current_frame.current_span = span;
            }
            match &block.terminator {
                Terminator::Unreachable { source } => {
                    break Err(RuntimeError::message(
                        "execution reached a path that nothing enters",
                        function_source_path.map(str::to_owned),
                        Some(source.span),
                    ));
                }
                Terminator::NoArmMatched { source } => {
                    break Err(RuntimeError::message(
                        ysa_mir::NO_ARM_MATCHED,
                        function_source_path.map(str::to_owned),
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
                        function_source_path.map(str::to_owned),
                        source.map(|source| source.span),
                    )?;
                    break Ok(value);
                }
                Terminator::Return { value: None, .. } => break Ok(RuntimeValue::Unit),
                Terminator::Goto { target, .. } => current = *target,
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
                            function_source_path.map(str::to_owned),
                            Some(source.span),
                        ));
                    }
                }
            }
        }
    })();
    state.pop_frame(frame);
    result
}

fn initialize_function_locals(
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
            function.source_path().map(str::to_owned),
            None,
        ));
    }
    let mut locals = vec![None; function.locals.len()];
    for (index, value) in args.into_iter().enumerate() {
        let local = &function.locals[index];
        let value = coerce_runtime_value(
            value,
            &local.ty,
            function.source_path().map(str::to_owned),
            None,
        )?;
        let local_id = u32::try_from(index).map_err(|_| {
            RuntimeError::message(
                "runtime local identifier exceeds the u32 identifier space",
                function.source_path().map(str::to_owned),
                None,
            )
        })?;
        set_local_value(
            &mut locals,
            LocalId(local_id),
            value,
            function.source_path().map(str::to_owned),
            None,
        )?;
    }
    Ok(locals)
}

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[test]
    fn nested_errors_pop_every_interpreter_frame() {
        for source in [
            "callee :: proc(divisor: i32) i32 { return 1 / divisor }\nmain :: proc() i32 { return callee(0) }",
            "callee :: proc() i32 { return callee() }\nmain :: proc() i32 { return callee() }",
        ] {
            let parsed = ysa_syntax::parse(source);
            let analysis = ysa_sema::analyze(&parsed.module);
            assert!(
                analysis.diagnostics.is_empty(),
                "{:?}",
                analysis.diagnostics
            );
            let module = ysa_mir::lower_to_mir(&analysis.module)
                .unwrap_or_else(|error| panic!("frame-cleanup fixture must lower: {error:?}"));
            let index = module
                .functions
                .iter()
                .position(|function| function.name == "main")
                .unwrap_or_else(|| panic!("frame-cleanup fixture needs main"));
            let mut state = RuntimeState::new(RuntimeConfig {
                max_call_depth: 4,
                ..RuntimeConfig::default()
            });
            let result = execute_function(
                &module,
                FunctionId(
                    u32::try_from(index)
                        .unwrap_or_else(|_| panic!("fixture function index too large")),
                ),
                vec![],
                &mut state,
            );
            assert!(result.is_err());
            assert!(
                state.frames().is_empty(),
                "execution error left interpreter frames behind"
            );
        }
    }
}
