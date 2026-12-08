//! Rvalue structural validation.

use super::gc_threads;
use super::{
    BasicBlockId, MirAggregateKind, MirFunction, MirModule, MirValidationError, Operand, Rvalue,
    Span, Type, block_error, mir_types_compatible, validate_address_of, validate_atomic_rvalue,
    validate_direct_call, validate_indirect_call, validate_memory_rvalue, validate_operand,
    validate_operand_has_type,
};
fn validate_volatile_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::VolatileLoad { pointer, .. } => {
            validate_volatile_pointer(module, function, block, pointer, false, span)
        }
        Rvalue::VolatileStore {
            ty, pointer, value, ..
        } => {
            validate_volatile_pointer(module, function, block, pointer, true, span)?;
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, ty, span)
        }
        _ => Ok(()),
    }
}

fn validate_indirect_call_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let Rvalue::CallPtr {
        ty,
        callee,
        params,
        return_type,
        args,
        ..
    } = value
    else {
        return Ok(());
    };
    validate_indirect_call(
        module,
        function,
        block,
        callee,
        params,
        return_type,
        args,
        ty,
        span,
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "rvalue dispatch is exhaustive in one place"
)]
pub(crate) fn validate_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::TypeTrace { ty, .. } => {
            if !matches!(ty, Type::UnknownArray {
                element, mutable: false, zero_terminated: false,
            } if element.as_ref() == &Type::U8)
            {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "type visitor must produce an immutable byte pointer",
                ));
            }
        }
        Rvalue::Assert {
            condition, info, ..
        } => {
            validate_operand(module, function, block, condition, span)?;
            validate_operand_has_type(module, function, block, condition, &Type::Bool, span)?;
            if info.captures.len() > ysa_diagnostics::assertion::ASSERT_CAPTURE_LIMIT {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "assertion capture limit exceeded",
                ));
            }
            if info
                .report
                .as_ref()
                .is_some_and(|report| report.capture_sources.len() != info.captures.len())
            {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "assertion source metadata does not match captures",
                ));
            }
            for capture in &info.captures {
                validate_operand(
                    module,
                    function,
                    block,
                    &capture.snapshot,
                    Some(capture.span),
                )?;
                validate_operand_has_type(
                    module,
                    function,
                    block,
                    &capture.snapshot,
                    &Type::Option(std::sync::Arc::new(capture.ty.clone())),
                    Some(capture.span),
                )?;
            }
        }
        Rvalue::Use { ty, operand, .. } => {
            validate_operand(module, function, block, operand, span)?;
            validate_operand_has_type(module, function, block, operand, ty, span)?;
        }
        Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => {
            validate_atomic_rvalue(module, function, block, value, span)?;
        }
        Rvalue::VolatileLoad { .. } | Rvalue::VolatileStore { .. } => {
            validate_volatile_rvalue(module, function, block, value, span)?;
        }
        Rvalue::Not { operand, .. } => {
            validate_operand(module, function, block, operand, span)?;
            validate_operand_has_type(module, function, block, operand, &Type::Bool, span)?;
        }
        Rvalue::Binary { ty, lhs, rhs, .. } | Rvalue::Compare { ty, lhs, rhs, .. } => {
            validate_operand(module, function, block, lhs, span)?;
            validate_operand(module, function, block, rhs, span)?;
            validate_operand_has_type(module, function, block, lhs, ty, span)?;
            validate_operand_has_type(module, function, block, rhs, ty, span)?;
        }
        Rvalue::AggregateStruct { .. } | Rvalue::Variant { .. } => {
            validate_constructed_value(module, function, block, value, span)?;
        }
        Rvalue::ArraySplat { ty, value, .. } => {
            let Type::FixedArray { element, .. } = ty else {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "array splat requires a fixed-array result type",
                ));
            };
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, element, span)?;
        }
        Rvalue::AddressOf {
            source, ty, place, ..
        } => validate_address_of(module, function, block, place, ty, source.span)?,
        Rvalue::Cast {
            source_ty, value, ..
        } => {
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, source_ty, span)?;
        }
        Rvalue::SliceIndex { .. }
        | Rvalue::SliceFromPtr { .. }
        | Rvalue::SliceRange { .. }
        | Rvalue::MemCopy { .. }
        | Rvalue::MemSet { .. } => {
            validate_memory_rvalue(module, function, block, value, span)?;
        }
        Rvalue::Call {
            ty,
            callee,
            args,
            params,
            safepoint,
            ..
        } => {
            validate_direct_call(module, function, block, callee, (args, params), ty, span)?;
            let requires_gc = match callee {
                super::CallTarget::Function(target) => {
                    module.functions[target.0 as usize].gc_enabled
                }
                super::CallTarget::Extern { .. } => false,
            };
            if *safepoint != requires_gc || (requires_gc && !function.gc_enabled) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "call safepoint or caller collector context disagrees with callee GC requirements",
                ));
            }
        }
        Rvalue::CallPtr { .. } => {
            validate_indirect_call_rvalue(module, function, block, value, span)?;
        }
        Rvalue::Closure {
            ty,
            function: target,
            environment,
            ..
        } => validate_closure(module, function, block, *target, environment, ty, span)?,
        Rvalue::ProtocolObject { .. } | Rvalue::ProtocolCall { .. } => {
            validate_protocol_rvalue(module, function, block, value, span)?;
        }
        Rvalue::GcSpawn { .. } => {
            gc_threads::validate_gc_spawn(module, function, block, value, span)?;
        }
        Rvalue::GcJoin { .. } => {
            gc_threads::validate_gc_join(module, function, block, value, span)?;
        }
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {
            if !function.gc_enabled {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "GC operation requires a collector context",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_constructed_value(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::AggregateStruct { ty, fields, .. } => {
            validate_aggregate(module, function, block, ty, fields, span)
        }
        Rvalue::Variant {
            ty,
            variant_index,
            payload,
            ..
        } => validate_variant(
            module,
            function,
            block,
            ty,
            *variant_index,
            payload.as_ref(),
            span,
        ),
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-construction rvalue reached value-construction validation",
        )),
    }
}

pub(crate) fn validate_protocol_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::ProtocolObject {
            ty,
            object,
            methods,
            ..
        } => validate_protocol_object(module, function, block, ty, object, methods, span),
        Rvalue::ProtocolCall { .. } => validate_protocol_call(module, function, block, value, span),
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-protocol rvalue reached protocol validation",
        )),
    }
}

pub(crate) fn validate_protocol_object(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    ty: &Type,
    object: &Operand,
    methods: &[crate::FunctionId],
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if !matches!(ty, Type::DynamicProtocol(_)) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "protocol object has non-protocol result type `{}`",
                ty.display()
            ),
        ));
    }
    validate_operand(module, function, block, object, span)?;
    let object_ty = module
        .operand_type(function, object)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if !matches!(object_ty, Type::Pointer { .. }) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "protocol object requires a pointer, found `{}`",
                object_ty.display()
            ),
        ));
    }
    for target in methods {
        let target_function = module.function(*target).ok_or_else(|| {
            block_error(
                module,
                function,
                block,
                span,
                format!("protocol method function `{target:?}` does not exist"),
            )
        })?;
        if target_function.gc_enabled {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "dynamic protocol method `{}` cannot use the garbage collector",
                    target_function.name
                ),
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_protocol_call(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let Rvalue::ProtocolCall {
        ty: result_ty,
        object,
        params,
        args,
        ..
    } = value
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "non-call rvalue reached protocol call validation",
        ));
    };
    validate_operand(module, function, block, object, span)?;
    let object_ty = module
        .operand_type(function, object)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if !matches!(object_ty, Type::DynamicProtocol(_)) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("protocol call receiver has type `{}`", object_ty.display()),
        ));
    }
    if params.len() != args.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "protocol call has {} arguments for {} parameters",
                args.len(),
                params.len()
            ),
        ));
    }
    for (arg, param) in args.iter().zip(params.iter()) {
        validate_operand(module, function, block, arg, span)?;
        validate_operand_has_type(module, function, block, arg, &param.ty, span)?;
    }
    if matches!(result_ty, Type::Type | Type::Unknown) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "protocol call has a compile-time-only result type",
        ));
    }
    Ok(())
}

pub(crate) fn validate_closure(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target: crate::FunctionId,
    environment: &Operand,
    callable_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operand(module, function, block, environment, span)?;
    let environment_ty = module
        .operand_type(function, environment)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if !matches!(environment_ty, Type::Pointer { .. }) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure environment must be a pointer".to_string(),
        ));
    }
    let target_function = module.function(target).ok_or_else(|| {
        block_error(
            module,
            function,
            block,
            span,
            format!("closure references unknown function {}", target.0),
        )
    })?;
    if target_function.gc_enabled {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure code cannot use the garbage collector".to_string(),
        ));
    }
    validate_closure_signature(
        module,
        function,
        block,
        target_function,
        &environment_ty,
        callable_ty,
        span,
    )
}

pub(crate) fn validate_closure_signature(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target_function: &MirFunction,
    environment_ty: &Type,
    callable_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let Type::Proc {
        params,
        return_type,
    } = callable_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure rvalue must produce a procedure type".to_string(),
        ));
    };
    if target_function.param_count != params.len() + 1 {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "closure code expects {} parameters, but environment plus callable arguments provide {}",
                target_function.param_count,
                params.len() + 1
            ),
        ));
    }
    let Some(target_environment) = target_function.locals.first() else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure code is missing its environment parameter".to_string(),
        ));
    };
    if !mir_types_compatible(&target_environment.ty, environment_ty) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure environment type disagrees with its code parameter".to_string(),
        ));
    }
    for (target_param, callable_param) in target_function
        .locals
        .iter()
        .skip(1)
        .take(target_function.param_count.saturating_sub(1))
        .zip(params.iter())
    {
        if !mir_types_compatible(&target_param.ty, &callable_param.ty)
            || !mir_types_compatible(&callable_param.ty, &target_param.ty)
        {
            return Err(block_error(
                module,
                function,
                block,
                span,
                "closure callable parameter type disagrees with its code procedure".to_string(),
            ));
        }
    }
    if !mir_types_compatible(&target_function.return_type, return_type)
        || !mir_types_compatible(return_type, &target_function.return_type)
    {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure callable return type disagrees with its code procedure".to_string(),
        ));
    }
    Ok(())
}

fn validate_union_aggregate(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    aggregate: &ysa_sema::AggregateType,
    member_types: &[Type],
    fields: &[Operand],
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if fields.len() != 1 {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "union `{}` expects exactly 1 initializing member, found {}",
                aggregate.name,
                fields.len()
            ),
        ));
    }
    let field = &fields[0];
    validate_operand(module, function, block, field, span)?;
    let actual_ty = module
        .operand_type(function, field)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if !member_types
        .iter()
        .any(|member| mir_types_compatible(member, &actual_ty))
    {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "union `{}` initializer has type `{}`, which names no declared member",
                aggregate.name,
                actual_ty.display()
            ),
        ));
    }
    Ok(())
}

pub(crate) fn validate_aggregate(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    ty: &Type,
    fields: &[Operand],
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let expected_fields: Vec<&Type> = match ty {
        Type::FixedArray { element, len } => {
            if u64::try_from(fields.len()).ok() != Some(*len) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!("fixed array expects {len} elements, found {}", fields.len()),
                ));
            }
            std::iter::repeat_n(element.as_ref(), fields.len()).collect()
        }
        Type::Aggregate(aggregate) => {
            let shape = module.structs.get_aggregate(aggregate).ok_or_else(|| {
                block_error(
                    module,
                    function,
                    block,
                    span,
                    format!("missing MIR aggregate shape for `{}`", aggregate.name),
                )
            })?;
            if shape.kind == MirAggregateKind::Union {
                return validate_union_aggregate(
                    module,
                    function,
                    block,
                    aggregate,
                    &shape.field_types,
                    fields,
                    span,
                );
            }
            if shape.kind != MirAggregateKind::Struct {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "aggregate construction requires a struct, found tag `{}`",
                        aggregate.name
                    ),
                ));
            }
            if shape.field_types.len() != fields.len() {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "aggregate `{}` expects {} fields, found {}",
                        aggregate.name,
                        shape.field_types.len(),
                        fields.len()
                    ),
                ));
            }
            shape.field_types.iter().collect()
        }
        other => {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "aggregate construction requires a struct or fixed array, found `{}`",
                    other.display()
                ),
            ));
        }
    };
    for (field, expected_ty) in fields.iter().zip(expected_fields) {
        validate_operand(module, function, block, field, span)?;
        validate_operand_has_type(module, function, block, field, expected_ty, span)?;
    }
    Ok(())
}

pub(crate) fn validate_variant(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let expected_payload = match ty {
        Type::Option(inner) => match variant_index {
            0 => None,
            1 => Some(inner.as_ref()),
            _ => {
                return Err(invalid_variant_index(
                    module,
                    function,
                    block,
                    ty,
                    variant_index,
                    span,
                ));
            }
        },
        Type::ErrorUnion { error, payload } => match variant_index {
            0 => Some(error.as_ref()),
            1 => Some(payload.as_ref()),
            _ => {
                return Err(invalid_variant_index(
                    module,
                    function,
                    block,
                    ty,
                    variant_index,
                    span,
                ));
            }
        },
        Type::Aggregate(aggregate) => {
            let shape = module.structs.get_aggregate(aggregate).ok_or_else(|| {
                block_error(
                    module,
                    function,
                    block,
                    span,
                    format!("missing MIR tag shape for `{}`", aggregate.name),
                )
            })?;
            if !matches!(shape.kind, MirAggregateKind::Tag { .. }) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "variant construction requires a tag, found struct `{}`",
                        aggregate.name
                    ),
                ));
            }
            shape
                .field_types
                .get(1 + variant_index as usize)
                .ok_or_else(|| {
                    invalid_variant_index(module, function, block, ty, variant_index, span)
                })
                .map(Some)?
        }
        other => {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "variant construction requires an option, error union, or tag, found `{}`",
                    other.display()
                ),
            ));
        }
    };
    match (expected_payload, payload) {
        (None | Some(Type::Unit), None) => Ok(()),
        (None, Some(_)) => Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "variant {variant_index} of `{}` does not accept a payload",
                ty.display()
            ),
        )),
        (Some(expected), Some(payload)) => {
            validate_operand(module, function, block, payload, span)?;
            validate_operand_has_type(module, function, block, payload, expected, span)
        }
        (Some(expected), None) => Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "variant {variant_index} of `{}` requires a `{}` payload",
                ty.display(),
                expected.display()
            ),
        )),
    }
}

pub(crate) fn invalid_variant_index(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    ty: &Type,
    variant_index: u32,
    span: Option<Span>,
) -> MirValidationError {
    block_error(
        module,
        function,
        block,
        span,
        format!(
            "variant index {variant_index} is out of bounds for `{}`",
            ty.display()
        ),
    )
}

fn validate_volatile_pointer(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    pointer: &Operand,
    require_mutable: bool,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operand(module, function, block, pointer, span)?;
    let pointer_ty = module
        .operand_type(function, pointer)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    match pointer_ty {
        Type::Pointer { mutable, pointee }
            if (!require_mutable || mutable) && pointee.supports_volatile_storage() =>
        {
            Ok(())
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "volatile access requires a scalar pointer with the requested mutability".to_string(),
        )),
    }
}
