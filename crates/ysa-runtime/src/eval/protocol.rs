use ysa_mir::{MirModule, Rvalue};
use ysa_sema::Type;

use crate::{
    place::coerce_runtime_value,
    state::RuntimeState,
    types::{RuntimeError, RuntimeFrameId, RuntimeValue},
};

use super::{execute_function, runtime_effective_type};
use crate::eval::{eval_operand, rvalue::invalid_rvalue_category};

pub(super) fn eval_protocol_object(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::ProtocolObject {
        object, methods, ..
    } = value
    else {
        return Err(invalid_rvalue_category(module, value, "protocol object"));
    };
    let RuntimeValue::Pointer(object) = eval_operand(module, object, frame, state)? else {
        return Err(RuntimeError::message(
            "protocol object did not evaluate to a pointer",
            state.source_path(module, frame).map(str::to_owned),
            Some(value.source().span),
        ));
    };
    Ok(RuntimeValue::ProtocolObject {
        object,
        methods: methods.to_vec(),
    })
}

pub(super) fn eval_protocol_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::ProtocolCall {
        source,
        ty,
        object,
        method_index,
        args,
        ..
    } = value
    else {
        return Err(invalid_rvalue_category(module, value, "protocol call"));
    };
    let RuntimeValue::ProtocolObject { object, methods } =
        eval_operand(module, object, frame, state)?
    else {
        return Err(RuntimeError::message(
            "runtime protocol call receiver is not a protocol object",
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        ));
    };
    let method_slot = usize::try_from(*method_index).map_err(|_| {
        RuntimeError::message(
            "runtime protocol method index exceeds the host address space",
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )
    })?;
    let target = methods.get(method_slot).copied().ok_or_else(|| {
        RuntimeError::message(
            format!("runtime protocol method slot {method_index} is missing"),
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )
    })?;
    let target_function = module.function(target).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime protocol method function `{target:?}` not found"),
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )
    })?;
    let mut values = Vec::with_capacity(args.len() + 1);
    values.push(RuntimeValue::Pointer(object));
    for (index, operand) in args.iter().enumerate() {
        let argument = eval_operand(module, operand, frame, state)?;
        let param_ty = target_function
            .locals
            .get(index + 1)
            .map(|local| &local.ty)
            .ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "runtime parameter {} missing for `{}`",
                        index + 1,
                        target_function.name
                    ),
                    state.source_path(module, frame).map(str::to_owned),
                    Some(source.span),
                )
            })?;
        values.push(coerce_runtime_value(
            argument,
            param_ty,
            state.source_path(module, frame).map(str::to_owned),
            Some(source.span),
        )?);
    }
    let result = execute_function(module, target, values, state)?;
    coerce_runtime_value(
        result,
        runtime_effective_type(ty, expected_ty),
        state.source_path(module, frame).map(str::to_owned),
        Some(source.span),
    )
}
