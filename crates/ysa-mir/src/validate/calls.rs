//! Call-target and callee-signature validation.

use super::{
    BasicBlockId, CallTarget, MirFunction, MirModule, MirValidationError, Operand, Span, Type,
    block_error, mir_types_compatible, validate_function_target, validate_operand,
    validate_operand_has_type,
};

pub(crate) fn validate_direct_call(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    callee: &CallTarget,
    call_arguments: (&[Operand], &[Type]),
    result_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let (arguments, params) = call_arguments;
    if arguments.len() != params.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "direct call has {} arguments for {} declared parameters",
                arguments.len(),
                params.len()
            ),
        ));
    }
    for (argument, param) in arguments.iter().zip(params) {
        validate_operand_has_type(module, function, block, argument, param, span)?;
    }
    let CallTarget::Function(target) = callee else {
        return Ok(());
    };
    validate_function_target(module, function, block, target.0, span)?;
    let target_function = &module.functions[target.0 as usize];
    validate_call_signature(
        module,
        function,
        block,
        arguments,
        &target_function.locals[..target_function.param_count],
        &target_function.return_type,
        result_ty,
        span,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "indirect-call validation needs caller context and the encoded procedure signature"
)]
pub(crate) fn validate_indirect_call(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    callee: &Operand,
    params: &ysa_sema::ProcTypeParams,
    return_type: &Type,
    arguments: &[Operand],
    result_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operand(module, function, block, callee, span)?;
    for argument in arguments {
        validate_operand(module, function, block, argument, span)?;
    }
    let callee_ty = Type::Proc {
        params: std::sync::Arc::clone(params),
        return_type: std::sync::Arc::new(return_type.clone()),
    };
    validate_operand_has_type(module, function, block, callee, &callee_ty, span)?;
    if arguments.len() != params.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "indirect call expects {} arguments, found {}",
                params.len(),
                arguments.len()
            ),
        ));
    }
    for (argument, param) in arguments.iter().zip(params.iter()) {
        validate_operand_has_type(module, function, block, argument, &param.ty, span)?;
    }
    if mir_types_compatible(result_ty, return_type) && mir_types_compatible(return_type, result_ty)
    {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "indirect call rvalue type `{}` disagrees with return type `{}`",
            result_ty.display(),
            return_type.display()
        ),
    ))
}

#[expect(
    clippy::too_many_arguments,
    reason = "call validation requires both caller context and the complete callee signature"
)]
pub(crate) fn validate_call_signature(
    module: &MirModule,
    caller: &MirFunction,
    block: BasicBlockId,
    arguments: &[Operand],
    parameters: &[crate::Local],
    return_type: &Type,
    rvalue_type: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if arguments.len() != parameters.len() {
        return Err(block_error(
            module,
            caller,
            block,
            span,
            format!(
                "call expects {} arguments, found {}",
                parameters.len(),
                arguments.len()
            ),
        ));
    }
    for (argument, parameter) in arguments.iter().zip(parameters) {
        validate_operand_has_type(module, caller, block, argument, &parameter.ty, span)?;
    }
    if !mir_types_compatible(rvalue_type, return_type)
        || !mir_types_compatible(return_type, rvalue_type)
    {
        return Err(block_error(
            module,
            caller,
            block,
            span,
            format!(
                "call rvalue type `{}` disagrees with callee return type `{}`",
                rvalue_type.display(),
                return_type.display()
            ),
        ));
    }
    Ok(())
}

/// Checks the signature attached to a code reference before analyses use it.
pub(super) fn validate_proc_reference(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target: crate::FunctionId,
    ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_function_target(module, function, block, target.0, span)?;
    let code = &module.functions[target.0 as usize];
    let valid = if let Type::Proc {
        params,
        return_type,
    } = ty
    {
        params.len() == code.param_count
            && params
                .iter()
                .zip(&code.locals[..code.param_count])
                .all(|(param, local)| {
                    mir_types_compatible(&param.ty, &local.ty)
                        && mir_types_compatible(&local.ty, &param.ty)
                })
            && mir_types_compatible(return_type, &code.return_type)
            && mir_types_compatible(&code.return_type, return_type)
    } else {
        false
    };
    if valid {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "procedure reference type `{}` disagrees with code procedure `{}`",
            ty.display(),
            code.name
        ),
    ))
}
