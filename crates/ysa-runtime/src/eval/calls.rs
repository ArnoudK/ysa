//! calls evaluation.
use super::protocol::eval_protocol_call_rvalue;
use super::rvalue::invalid_rvalue_category;
use super::{eval_operand, execute_function, runtime_effective_type};
use crate::place::coerce_runtime_value;
use crate::state::RuntimeState;
use crate::types::{RuntimeError, RuntimeFrameId, RuntimeValue};
use ysa_mir::{MirModule, Rvalue};
use ysa_sema::Type;
pub(super) fn eval_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Call { .. } => eval_direct_call_rvalue(module, value, frame, expected_ty, state),
        Rvalue::CallPtr { .. } => {
            eval_indirect_call_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::ProtocolCall { .. } => {
            eval_protocol_call_rvalue(module, value, frame, expected_ty, state)
        }
        _ => Err(invalid_rvalue_category(module, value, "call")),
    }
}

fn eval_direct_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::Call {
        source,
        ty,
        callee,
        args,
        ..
    } = value
    else {
        return Err(invalid_rvalue_category(module, value, "direct call"));
    };
    let function_id = match callee {
        ysa_mir::CallTarget::Function(id) => *id,
        ysa_mir::CallTarget::Extern { symbol, .. } => {
            return Err(RuntimeError::message(
                format!("runtime cannot execute extern function `{symbol}`"),
                state.source_path(module, frame).map(str::to_owned),
                Some(source.span),
            ));
        }
    };
    let function = module.function(function_id).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime function `{callee:?}` not found"),
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )
    })?;
    let mut values = Vec::with_capacity(args.len());
    for (index, operand) in args.iter().enumerate() {
        let value = eval_operand(module, operand, frame, state)?;
        let param_ty = function
            .locals
            .get(index)
            .map(|local| &local.ty)
            .ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "runtime parameter {} missing for `{}`",
                        index, function.name
                    ),
                    state.source_path(module, frame).map(str::to_owned),
                    Some(source.span),
                )
            })?;
        values.push(coerce_runtime_value(
            value,
            param_ty,
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )?);
    }
    let value = execute_function(module, function_id, values, state)?;
    let effective_ty = runtime_effective_type(ty, expected_ty);
    coerce_runtime_value(
        value,
        effective_ty,
        state.source_path(module, frame).map(str::to_owned),
        Some(source.span),
    )
}

fn eval_indirect_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::CallPtr {
        source,
        ty,
        callee,
        args,
        ..
    } = value
    else {
        return Err(invalid_rvalue_category(module, value, "indirect call"));
    };
    let (callee, environment) = match eval_operand(module, callee, frame, state)? {
        RuntimeValue::ProcRef(callee) => (callee, None),
        RuntimeValue::Closure {
            function,
            environment,
        } => (function, Some(environment)),
        _ => {
            return Err(RuntimeError::message(
                "runtime indirect call callee is not a proc",
                state.source_path(module, frame).map(str::to_owned),
                Some(source.span),
            ));
        }
    };
    let function = module.function(callee).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime function `{callee:?}` not found"),
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )
    })?;
    let environment_offset = usize::from(environment.is_some());
    let mut values = Vec::with_capacity(args.len() + environment_offset);
    if let Some(environment) = environment {
        values.push(RuntimeValue::Pointer(environment));
    }
    for (index, operand) in args.iter().enumerate() {
        let value = eval_operand(module, operand, frame, state)?;
        let param_ty = function
            .locals
            .get(index + environment_offset)
            .map(|local| &local.ty)
            .ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "runtime parameter {} missing for `{}`",
                        index, function.name
                    ),
                    state.source_path(module, frame).map(str::to_owned),
                    Some(source.span),
                )
            })?;
        values.push(coerce_runtime_value(
            value,
            param_ty,
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )?);
    }
    let value = execute_function(module, callee, values, state)?;
    let effective_ty = runtime_effective_type(ty, expected_ty);
    coerce_runtime_value(
        value,
        effective_ty,
        state.source_path(module, frame).map(str::to_owned),
        Some(source.span),
    )
}
