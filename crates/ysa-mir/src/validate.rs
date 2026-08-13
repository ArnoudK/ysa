use std::fmt;

use ysa_diagnostics::Span;
use ysa_sema::{MemoryOrder, Type};

use crate::{
    AtomicRmwOp, BasicBlockId, CallTarget, Constant, MirAggregateKind, MirFunction, MirModule,
    Operand, Place, PlaceIndex, Rvalue, Statement, Terminator,
};

mod gc_threads;

#[derive(Clone, Debug, PartialEq, Eq)]
/// MIR representation of `MirValidationError`.
pub struct MirValidationError {
    /// Source file containing the malformed MIR, when known.
    pub source_path: Option<String>,
    /// Source range responsible for the malformed MIR, when known.
    pub span: Option<Span>,
    /// The `function` component.
    pub function: Option<String>,
    /// The `block` component.
    pub block: Option<BasicBlockId>,
    /// The `message` component.
    pub message: String,
}

impl fmt::Display for MirValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.function, self.block) {
            (Some(function), Some(block)) => write!(
                formatter,
                "invalid MIR in function `{function}`, block {}: {}",
                block.0, self.message
            ),
            (Some(function), None) => {
                write!(
                    formatter,
                    "invalid MIR in function `{function}`: {}",
                    self.message
                )
            }
            (None, _) => write!(formatter, "invalid MIR: {}", self.message),
        }
    }
}

impl std::error::Error for MirValidationError {}

/// Validates all MIR functions and their control-flow graphs.
///
/// # Errors
///
/// Returns the first structural MIR invariant violation with source context when available.
pub fn validate_mir(module: &MirModule) -> Result<(), MirValidationError> {
    for function in &module.functions {
        validate_function(module, function)?;
    }
    Ok(())
}

fn validate_function(module: &MirModule, function: &MirFunction) -> Result<(), MirValidationError> {
    if function.param_count > function.locals.len() {
        return Err(function_error(
            module,
            function,
            format!(
                "parameter count {} exceeds local count {}",
                function.param_count,
                function.locals.len()
            ),
        ));
    }
    if function.blocks.is_empty() {
        return Err(function_error(
            module,
            function,
            "function has no entry block",
        ));
    }

    for (index, block) in function.blocks.iter().enumerate() {
        if block.id.0 as usize != index {
            return Err(block_error(
                module,
                function,
                block.id,
                block_source(block),
                format!("block id does not match its index {index}"),
            ));
        }
        for statement in &block.statements {
            validate_statement(module, function, block.id, statement)?;
        }
        validate_terminator(module, function, block.id, &block.terminator)?;
    }
    Ok(())
}

fn validate_statement(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    statement: &Statement,
) -> Result<(), MirValidationError> {
    match statement {
        Statement::Assign { target, value, .. } => {
            let span = Some(statement_source(statement).span);
            validate_place(module, function, block, target, span)?;
            validate_rvalue(module, function, block, value, span)?;
            let target_ty = module
                .place_type(function, target)
                .map_err(|error| block_error(module, function, block, span, error.message))?;
            let value_ty = value.result_type();
            if !mir_types_compatible(&target_ty, &value_ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "assignment target has type `{}`, but its rvalue produces `{}`",
                        target_ty.display(),
                        value_ty.display()
                    ),
                ));
            }
            Ok(())
        }
        Statement::Eval { value, .. } => validate_rvalue(
            module,
            function,
            block,
            value,
            Some(statement_source(statement).span),
        ),
    }
}

fn validate_terminator(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    terminator: &Terminator,
) -> Result<(), MirValidationError> {
    match terminator {
        Terminator::Unreachable { .. } => {}
        Terminator::Return { value, .. } => {
            let span = terminator_source(terminator).map(|source| source.span);
            let expects_value = function.return_type != Type::Unit;
            if expects_value != value.is_some() {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    if expects_value {
                        "non-void return has no value"
                    } else {
                        "void return unexpectedly has a value"
                    },
                ));
            }
            if let Some(value) = value {
                validate_operand(module, function, block, value, span)?;
                let value_ty = module
                    .operand_type(function, value)
                    .map_err(|error| block_error(module, function, block, span, error.message))?;
                if !mir_types_compatible(&function.return_type, &value_ty) {
                    return Err(block_error(
                        module,
                        function,
                        block,
                        span,
                        format!(
                            "return expects `{}`, but its operand has type `{}`",
                            function.return_type.display(),
                            value_ty.display()
                        ),
                    ));
                }
            }
        }
        Terminator::Goto { target } => validate_target(module, function, block, *target, None)?,
        Terminator::Switch {
            source,
            discr,
            arms,
            otherwise,
            ..
        } => {
            validate_operand(module, function, block, discr, Some(source.span))?;
            for (_, target) in arms {
                validate_target(module, function, block, *target, Some(source.span))?;
            }
            if let Some(target) = otherwise {
                validate_target(module, function, block, *target, Some(source.span))?;
            }
        }
    }
    Ok(())
}

fn validate_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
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
        | Rvalue::SliceRange { .. }
        | Rvalue::MemCopy { .. }
        | Rvalue::MemSet { .. }
        | Rvalue::GcAllocator { .. }
        | Rvalue::Collect { .. }
        | Rvalue::Alloc { .. }
        | Rvalue::Realloc { .. }
        | Rvalue::Free { .. } => {
            validate_memory_rvalue(module, function, block, value, span)?;
        }
        Rvalue::Call {
            ty,
            callee,
            args,
            abi,
            c_variadic,
            fixed_param_count,
            ..
        } => validate_direct_call_rvalue(
            module,
            function,
            block,
            callee,
            args,
            ty,
            *abi,
            *c_variadic,
            *fixed_param_count,
            span,
        )?,
        Rvalue::CallPtr {
            ty,
            callee,
            params,
            return_type,
            args,
            ..
        } => validate_indirect_call(
            module,
            function,
            block,
            callee,
            params,
            return_type,
            args,
            ty,
            span,
        )?,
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
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {}
    }
    Ok(())
}

fn validate_constructed_value(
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

fn validate_protocol_rvalue(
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

fn validate_protocol_object(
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
    if !matches!(
        object_ty,
        Type::Pointer {
            gc_managed: false,
            ..
        }
    ) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "protocol object requires a non-GC pointer, found `{}`",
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

fn validate_protocol_call(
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

fn validate_closure(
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
    if !matches!(
        environment_ty,
        Type::Pointer {
            gc_managed: false,
            ..
        }
    ) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure environment must be a non-GC pointer".to_string(),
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

fn validate_closure_signature(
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
        c_variadic: false,
        return_type,
    } = callable_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "closure rvalue must produce a non-variadic procedure type".to_string(),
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

#[expect(
    clippy::too_many_arguments,
    reason = "direct-call validation consumes the explicit MIR call contract"
)]
fn validate_direct_call_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    callee: &CallTarget,
    args: &[Operand],
    ty: &Type,
    abi: crate::CallAbi,
    c_variadic: bool,
    fixed_param_count: usize,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if fixed_param_count > args.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "call fixed parameter count exceeds its argument count".to_string(),
        ));
    }
    if c_variadic && matches!(abi, crate::CallAbi::Ysa) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "C-variadic call uses the YSA calling convention".to_string(),
        ));
    }
    validate_direct_call(module, function, block, callee, args, ty, span)
}

fn validate_aggregate(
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

fn validate_variant(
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
            if shape.kind != MirAggregateKind::Tag {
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

fn invalid_variant_index(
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

fn validate_atomic_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::AtomicInit { ty, value, .. } => {
            let Type::Atomic(inner) = ty else {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "atomic initialization result must have an atomic type",
                ));
            };
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, inner, span)
        }
        Rvalue::AtomicLoad {
            ty, pointer, order, ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, false, span)?;
            validate_atomic_load_order(module, function, block, *order, span)
        }
        Rvalue::AtomicStore {
            ty,
            pointer,
            value,
            order,
            ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, true, span)?;
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, ty, span)?;
            validate_atomic_store_order(module, function, block, *order, span)
        }
        Rvalue::AtomicRmw {
            ty,
            pointer,
            op,
            value,
            ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, true, span)?;
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, ty, span)?;
            if !atomic_rmw_type_supported(*op, ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!("atomic {op:?} does not support `{}`", ty.display()),
                ));
            }
            Ok(())
        }
        Rvalue::AtomicCompareExchange {
            ty,
            pointer,
            expected,
            desired,
            success,
            failure,
            ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, true, span)?;
            validate_operands(module, function, block, &[expected, desired], span)?;
            validate_operand_has_type(module, function, block, expected, ty, span)?;
            validate_operand_has_type(module, function, block, desired, ty, span)?;
            if !valid_compare_exchange_failure_order(*success, *failure) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "compare-exchange failure ordering is invalid or stronger than success",
                ));
            }
            Ok(())
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-atomic rvalue reached atomic validation",
        )),
    }
}

fn validate_atomic_load_order(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    order: MemoryOrder,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if matches!(order, MemoryOrder::Release | MemoryOrder::AcqRel) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "atomic load cannot use release or acquire-release ordering",
        ));
    }
    Ok(())
}

fn validate_atomic_store_order(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    order: MemoryOrder,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if matches!(order, MemoryOrder::Acquire | MemoryOrder::AcqRel) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "atomic store cannot use acquire or acquire-release ordering",
        ));
    }
    Ok(())
}

fn validate_atomic_pointer(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    pointer: &Operand,
    value_ty: &Type,
    require_mutable: bool,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operand(module, function, block, pointer, span)?;
    let pointer_ty = module
        .operand_type(function, pointer)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    match pointer_ty {
        Type::Pointer {
            pointee, mutable, ..
        } if !require_mutable || mutable => match pointee.as_ref() {
            Type::Atomic(inner) if mir_types_compatible(value_ty, inner) => Ok(()),
            Type::Atomic(inner) => Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "atomic pointer contains `{}`, but operation uses `{}`",
                    inner.display(),
                    value_ty.display()
                ),
            )),
            _ => Err(block_error(
                module,
                function,
                block,
                span,
                "atomic operation pointer must point to atomic storage",
            )),
        },
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            if require_mutable {
                "atomic mutation requires a mutable pointer"
            } else {
                "atomic load requires a pointer"
            },
        )),
    }
}

fn atomic_rmw_type_supported(op: AtomicRmwOp, ty: &Type) -> bool {
    let integer = matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::U8 | Type::U16 | Type::U32 | Type::U64
    );
    match op {
        AtomicRmwOp::Exchange => integer || matches!(ty, Type::Bool | Type::Pointer { .. }),
        AtomicRmwOp::Add | AtomicRmwOp::Sub => integer,
        AtomicRmwOp::And | AtomicRmwOp::Or | AtomicRmwOp::Xor => {
            integer || matches!(ty, Type::Bool)
        }
    }
}

fn valid_compare_exchange_failure_order(success: MemoryOrder, failure: MemoryOrder) -> bool {
    match failure {
        MemoryOrder::Release | MemoryOrder::AcqRel => false,
        MemoryOrder::Relaxed => true,
        MemoryOrder::Acquire => matches!(
            success,
            MemoryOrder::Acquire | MemoryOrder::AcqRel | MemoryOrder::SeqCst
        ),
        MemoryOrder::SeqCst => matches!(success, MemoryOrder::SeqCst),
    }
}

fn validate_memory_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => {
            validate_operands(module, function, block, &[slice, index], span)?;
            validate_slice_element(module, function, block, slice, element_ty, span)?;
            validate_integer_operand(module, function, block, index, "slice index", span)
        }
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            validate_operands(module, function, block, &[slice, start], span)?;
            let source_ty = module
                .operand_type(function, slice)
                .map_err(|error| block_error(module, function, block, span, error.message))?;
            if !matches!(source_ty, Type::Slice { .. }) || !mir_types_compatible(ty, &source_ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "slice range result `{}` is incompatible with source `{}`",
                        ty.display(),
                        source_ty.display()
                    ),
                ));
            }
            validate_integer_operand(module, function, block, start, "slice range start", span)?;
            if let Some(end) = end {
                validate_operand(module, function, block, end, span)?;
                validate_integer_operand(module, function, block, end, "slice range end", span)?;
            }
            Ok(())
        }
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            validate_operands(module, function, block, &[dst, src], span)?;
            validate_mem_copy_operands(module, function, block, dst, src, span)?;
            count.as_ref().map_or(Ok(()), |count| {
                validate_integer_operand(module, function, block, count, "memory copy count", span)
            })
        }
        Rvalue::MemSet { dst, value, .. } => {
            validate_operands(module, function, block, &[dst, value], span)?;
            let dst_ty = module
                .operand_type(function, dst)
                .map_err(|error| block_error(module, function, block, span, error.message))?;
            let Type::Slice { element, .. } = dst_ty else {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "memory set destination must be a slice",
                ));
            };
            validate_operand_has_type(module, function, block, value, &element, span)
        }
        Rvalue::GcAllocator { gc, .. } | Rvalue::Collect { gc, .. } => {
            validate_operand(module, function, block, gc, span)?;
            validate_operand_has_type(module, function, block, gc, &Type::Gc, span)
        }
        Rvalue::Alloc { .. } | Rvalue::Realloc { .. } | Rvalue::Free { .. } => {
            validate_allocation_rvalue(module, function, block, value, span)
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-memory rvalue reached memory validation",
        )),
    }
}

fn validate_allocation_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            validate_operands(module, function, block, &[allocator_value, count], span)?;
            validate_operand_has_type(
                module,
                function,
                block,
                allocator_value,
                &Type::Allocator,
                span,
            )?;
            validate_integer_operand(module, function, block, count, "allocation count", span)?;
            validate_allocation_result_type(module, function, block, ty, element_ty, span)
        }
        Rvalue::Realloc {
            allocator_value,
            ty,
            value,
            count,
            ..
        } => {
            validate_operands(
                module,
                function,
                block,
                &[allocator_value, value, count],
                span,
            )?;
            validate_operand_has_type(
                module,
                function,
                block,
                allocator_value,
                &Type::Allocator,
                span,
            )?;
            validate_operand_has_type(module, function, block, value, ty, span)?;
            validate_integer_operand(module, function, block, count, "reallocation count", span)
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => {
            validate_operands(module, function, block, &[allocator_value, value], span)?;
            validate_operand_has_type(
                module,
                function,
                block,
                allocator_value,
                &Type::Allocator,
                span,
            )
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-allocation rvalue reached allocation validation",
        )),
    }
}

fn validate_integer_operand(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    role: &str,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let ty = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if is_integer_type(&ty) {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!("{role} must be an integer, found `{}`", ty.display()),
    ))
}

fn validate_mem_copy_operands(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    dst: &Operand,
    src: &Operand,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let dst_ty = module
        .operand_type(function, dst)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let src_ty = module
        .operand_type(function, src)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let Type::Slice {
        element: dst_element,
        zero_terminated: dst_zero,
        mutable: true,
        gc_managed: dst_gc,
        allocator: dst_allocator,
    } = &dst_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "memory copy destination must be a mutable slice, found `{}`",
                dst_ty.display()
            ),
        ));
    };
    let Type::Slice {
        element: src_element,
        zero_terminated: src_zero,
        gc_managed: src_gc,
        allocator: src_allocator,
        ..
    } = &src_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "memory copy source must be a slice, found `{}`",
                src_ty.display()
            ),
        ));
    };
    if dst_element != src_element
        || dst_zero != src_zero
        || dst_gc != src_gc
        || dst_allocator != src_allocator
    {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!(
                "memory copy slice storage mismatch: destination `{}`, source `{}`",
                dst_ty.display(),
                src_ty.display()
            ),
        ));
    }
    Ok(())
}

fn validate_slice_element(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    expected_element: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let sequence_ty = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    let actual_element = match &sequence_ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => element.as_ref().clone(),
        Type::String => Type::U8,
        _ => {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "sequence index requires a slice, array, or string, found `{}`",
                    sequence_ty.display()
                ),
            ));
        }
    };
    if mir_types_compatible(expected_element, &actual_element)
        && mir_types_compatible(&actual_element, expected_element)
    {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "sequence index element type `{}` disagrees with source element `{}`",
            expected_element.display(),
            actual_element.display()
        ),
    ))
}

fn validate_allocation_result_type(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    result_ty: &Type,
    element_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let actual_element = match result_ty {
        Type::Pointer { pointee, .. } => pointee.as_ref(),
        Type::Slice { element, .. } => element.as_ref(),
        _ => {
            return Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "allocation result must be a pointer or slice, found `{}`",
                    result_ty.display()
                ),
            ));
        }
    };
    if mir_types_compatible(element_ty, actual_element)
        && mir_types_compatible(actual_element, element_ty)
    {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "allocation element type `{}` disagrees with result element `{}`",
            element_ty.display(),
            actual_element.display()
        ),
    ))
}

fn validate_address_of(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    place: &Place,
    result_ty: &Type,
    span: Span,
) -> Result<(), MirValidationError> {
    validate_place(module, function, block, place, Some(span))?;
    let pointee = module
        .place_type(function, place)
        .map_err(|error| block_error(module, function, block, Some(span), error.message))?;
    let Type::Pointer {
        pointee: result_pointee,
        ..
    } = result_ty
    else {
        return Err(block_error(
            module,
            function,
            block,
            Some(span),
            format!(
                "address-of rvalue must produce a pointer, found `{}`",
                result_ty.display()
            ),
        ));
    };
    if mir_types_compatible(result_pointee, &pointee) {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        Some(span),
        format!(
            "address-of pointer targets `{}`, but the place has type `{}`",
            result_pointee.display(),
            pointee.display()
        ),
    ))
}

fn validate_direct_call(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    callee: &CallTarget,
    arguments: &[Operand],
    result_ty: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    for argument in arguments {
        validate_operand(module, function, block, argument, span)?;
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
fn validate_indirect_call(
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
        c_variadic: false,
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

fn validate_operands(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operands: &[&Operand],
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    for operand in operands {
        validate_operand(module, function, block, operand, span)?;
    }
    Ok(())
}

fn validate_operand(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match operand {
        Operand::Copy(place) => validate_place(module, function, block, place, span),
        Operand::Const(Constant::ProcRef {
            function: target, ..
        }) => validate_function_target(module, function, block, target.0, span),
        Operand::Const(_) => Ok(()),
    }
}

fn validate_place(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    place: &Place,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_local(module, function, block, place.local.0, span)?;
    for projection in &place.projections {
        if let crate::Projection::Index(PlaceIndex::Local(local)) = projection {
            validate_local(module, function, block, local.0, span)?;
            let index_ty = &function.locals[local.0 as usize].ty;
            if !is_integer_type(index_ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!(
                        "index local {} must have an integer type, found `{}`",
                        local.0,
                        index_ty.display()
                    ),
                ));
            }
        }
    }
    module
        .place_type(function, place)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    Ok(())
}

fn is_integer_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::ConstInt
    )
}

fn mir_types_compatible(expected: &Type, actual: &Type) -> bool {
    if expected == actual
        || (*actual == Type::ConstInt
            && (is_integer_type(expected) || matches!(expected, Type::Flags { .. })))
    {
        return true;
    }
    match (expected, actual) {
        (
            Type::Pointer {
                pointee: expected_pointee,
                mutable: expected_mutable,
                gc_managed: expected_gc,
                allocator: expected_allocator,
            },
            Type::Pointer {
                pointee: actual_pointee,
                mutable: actual_mutable,
                gc_managed: actual_gc,
                allocator: actual_allocator,
            },
        ) => {
            expected_gc == actual_gc
                && (!expected_mutable || *actual_mutable)
                && (expected_allocator.is_none() || expected_allocator == actual_allocator)
                && mir_types_compatible(expected_pointee, actual_pointee)
        }
        (
            Type::Slice {
                element: expected_element,
                zero_terminated: expected_zero,
                mutable: expected_mutable,
                gc_managed: expected_gc,
                allocator: expected_allocator,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero,
                mutable: actual_mutable,
                gc_managed: actual_gc,
                allocator: actual_allocator,
            },
        ) => {
            expected_zero == actual_zero
                && expected_gc == actual_gc
                && (!expected_mutable || *actual_mutable)
                && (expected_allocator.is_none() || expected_allocator == actual_allocator)
                && mir_types_compatible(expected_element, actual_element)
        }
        (
            Type::Slice {
                element,
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            },
            Type::String,
        ) => element.as_ref() == &Type::U8,
        (
            Type::Proc {
                params: expected_params,
                c_variadic: expected_variadic,
                return_type: expected_return,
            },
            Type::Proc {
                params: actual_params,
                c_variadic: actual_variadic,
                return_type: actual_return,
            },
        ) => {
            expected_variadic == actual_variadic
                && expected_params.len() == actual_params.len()
                && expected_params
                    .iter()
                    .zip(actual_params.iter())
                    .all(|(expected, actual)| {
                        mir_types_compatible(&expected.ty, &actual.ty)
                            && mir_types_compatible(&actual.ty, &expected.ty)
                    })
                && mir_types_compatible(expected_return, actual_return)
                && mir_types_compatible(actual_return, expected_return)
        }
        _ => false,
    }
}

fn validate_operand_has_type(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    operand: &Operand,
    expected: &Type,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    let actual = module
        .operand_type(function, operand)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    if mir_types_compatible(expected, &actual) {
        return Ok(());
    }
    Err(block_error(
        module,
        function,
        block,
        span,
        format!(
            "operand expects `{}`, but has type `{}`",
            expected.display(),
            actual.display()
        ),
    ))
}

#[expect(
    clippy::too_many_arguments,
    reason = "call validation requires both caller context and the complete callee signature"
)]
fn validate_call_signature(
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

fn validate_local(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    local: u32,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if local as usize >= function.locals.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("local {local} does not exist"),
        ));
    }
    Ok(())
}

fn validate_target(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target: BasicBlockId,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if target.0 as usize >= function.blocks.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("target block {} does not exist", target.0),
        ));
    }
    Ok(())
}

fn validate_function_target(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    target: u32,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if target as usize >= module.functions.len() {
        return Err(block_error(
            module,
            function,
            block,
            span,
            format!("target function {target} does not exist"),
        ));
    }
    Ok(())
}

fn function_error(
    module: &MirModule,
    function: &MirFunction,
    message: impl Into<String>,
) -> MirValidationError {
    MirValidationError {
        source_path: module.source_path.clone(),
        span: None,
        function: Some(function.canonical_path.mangle()),
        block: None,
        message: message.into(),
    }
}

fn block_error(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    span: Option<Span>,
    message: impl Into<String>,
) -> MirValidationError {
    MirValidationError {
        source_path: module.source_path.clone(),
        span,
        function: Some(function.canonical_path.mangle()),
        block: Some(block),
        message: message.into(),
    }
}

fn statement_source(statement: &Statement) -> crate::SourceInfo {
    match statement {
        Statement::Assign { source, .. } | Statement::Eval { source, .. } => *source,
    }
}

fn terminator_source(terminator: &Terminator) -> Option<crate::SourceInfo> {
    match terminator {
        Terminator::Unreachable { source } | Terminator::Switch { source, .. } => Some(*source),
        Terminator::Return { source, .. } => *source,
        Terminator::Goto { .. } => None,
    }
}

fn block_source(block: &crate::BasicBlock) -> Option<Span> {
    block
        .statements
        .first()
        .map(statement_source)
        .or_else(|| terminator_source(&block.terminator))
        .map(|source| source.span)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ysa_diagnostics::Span;
    use ysa_sema::{CanonicalPath, ModuleKey};

    use super::*;
    use crate::{
        BasicBlock, Local, LocalId, MirStructTable, PlaceProjections, Projection, SourceInfo,
    };

    fn module_with_terminator(terminator: Terminator) -> MirModule {
        MirModule {
            source_path: Some("test.ysa".to_string()),
            line_starts: vec![0],
            structs: MirStructTable::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_path: CanonicalPath::new(ModuleKey::SourcePath("test.ysa".into()))
                    .child("main"),
                export: None,
                gc_enabled: false,
                param_count: 0,
                locals: vec![],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![],
                    terminator,
                }],
                return_type: Type::I32,
            }],
        }
    }

    #[test]
    fn rejects_missing_non_void_return_value() {
        let module = module_with_terminator(Terminator::Return {
            source: None,
            value: None,
        });
        let Err(error) = validate_mir(&module) else {
            panic!("expected missing-return validation error");
        };
        assert!(error.message.contains("non-void return has no value"));
    }

    #[test]
    fn rejects_invalid_control_flow_target() {
        let module = module_with_terminator(Terminator::Goto {
            target: BasicBlockId(4),
        });
        let Err(error) = validate_mir(&module) else {
            panic!("expected invalid-target validation error");
        };
        assert!(error.message.contains("target block 4 does not exist"));
    }

    #[test]
    fn rejects_c_variadic_call_with_ysa_abi() {
        let span = Span::new(4, 12);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::Call {
                    source: SourceInfo { span },
                    ty: Type::I32,
                    callee: CallTarget::Extern("invalid".to_string()),
                    abi: crate::CallAbi::Ysa,
                    safepoint: false,
                    c_variadic: true,
                    fixed_param_count: 0,
                    args: Box::default(),
                },
            });
        let Err(error) = validate_mir(&module) else {
            panic!("expected C-variadic ABI validation error");
        };
        assert!(
            error
                .message
                .contains("C-variadic call uses the YSA calling convention")
        );
        assert_eq!(error.span, Some(span));
    }

    #[test]
    fn rejects_closure_with_unknown_code_identity_at_source_location() {
        let span = Span::new(12, 31);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "environment".to_string(),
            definition_span: Some(span),
            ty: Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: true,
                gc_managed: false,
                allocator: None,
            },
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::Closure {
                    source: SourceInfo { span },
                    ty: Type::Proc {
                        params: Arc::from([]),
                        c_variadic: false,
                        return_type: Arc::new(Type::I32),
                    },
                    function: crate::FunctionId(9),
                    environment: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("closure with unknown code must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("unknown function 9"));
    }

    #[test]
    fn rejects_protocol_table_with_unknown_method_identity_at_source_location() {
        let span = Span::new(18, 44);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "object".to_string(),
            definition_span: Some(span),
            ty: Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: true,
                gc_managed: false,
                allocator: None,
            },
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::ProtocolObject {
                    source: SourceInfo { span },
                    ty: Type::DynamicProtocol(ysa_sema::AggregateType::unresolved("Writer")),
                    object: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    methods: vec![crate::FunctionId(9)].into_boxed_slice(),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("protocol table with unknown method must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("does not exist"));
    }

    #[test]
    fn rejects_invalid_atomic_ordering_with_source_location() {
        let span = Span::new(8, 27);
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo { span }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "atomic_ptr".to_string(),
            definition_span: Some(span),
            ty: Type::Pointer {
                pointee: Arc::new(Type::Atomic(Arc::new(Type::I32))),
                mutable: false,
                gc_managed: false,
                allocator: None,
            },
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo { span },
                value: Rvalue::AtomicLoad {
                    source: SourceInfo { span },
                    ty: Type::I32,
                    pointer: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    order: MemoryOrder::Release,
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("invalid atomic load ordering must be rejected");
        };
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("atomic load cannot use release"));
    }

    #[test]
    fn preserves_source_location_for_invalid_statement_local() {
        let mut module = module_with_terminator(Terminator::Return {
            source: Some(SourceInfo {
                span: Span::new(20, 26),
            }),
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 16),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: Span::new(12, 16),
                    },
                    ty: Type::I32,
                    operand: Operand::Copy(Place {
                        local: LocalId(7),
                        projections: PlaceProjections::new(),
                    }),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected invalid-local validation error");
        };
        assert_eq!(error.source_path.as_deref(), Some("test.ysa"));
        assert_eq!(error.span, Some(Span::new(12, 16)));
        assert!(error.message.contains("local 7 does not exist"));
    }

    #[test]
    fn rejects_projection_incompatible_with_local_type() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "value".to_string(),
            definition_span: Some(Span::new(2, 7)),
            ty: Type::I32,
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 18),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: Span::new(12, 18),
                    },
                    ty: Type::I32,
                    operand: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::from_vec(vec![Projection::Deref]),
                    }),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected invalid-projection validation error");
        };
        assert_eq!(error.span, Some(Span::new(12, 18)));
        assert!(
            error
                .message
                .contains("deref projection requires a pointer")
        );
    }

    #[test]
    fn rejects_assignment_rvalue_type_mismatch() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "value".to_string(),
            definition_span: Some(Span::new(2, 7)),
            ty: Type::I32,
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Assign {
                source: SourceInfo {
                    span: Span::new(12, 17),
                },
                target: Place {
                    local: LocalId(0),
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source: SourceInfo {
                        span: Span::new(12, 17),
                    },
                    ty: Type::Bool,
                    operand: Operand::Const(Constant::Bool(true)),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected assignment-type validation error");
        };
        assert_eq!(error.span, Some(Span::new(12, 17)));
        assert!(error.message.contains("assignment target has type `i32`"));
    }

    #[test]
    fn rejects_slice_index_with_non_sequence_operand() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].locals.push(Local {
            name: "value".to_string(),
            definition_span: Some(Span::new(2, 7)),
            ty: Type::I32,
            mutable: false,
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::SliceIndex {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    element_ty: Type::I32,
                    slice: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    index: Operand::Const(Constant::Int(0)),
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("expected sequence-index validation error");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(error.message.contains("sequence index requires"));
    }

    #[test]
    fn rejects_fixed_array_with_wrong_element_count() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::AggregateStruct {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    ty: Type::FixedArray {
                        element: Arc::new(Type::I32),
                        len: 2,
                    },
                    fields: vec![Operand::Const(Constant::Int(1))],
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("wrong array length must be rejected");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(error.message.contains("expects 2 elements, found 1"));
    }

    #[test]
    fn rejects_option_some_without_payload() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::Variant {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    ty: Type::Option(Arc::new(Type::I32)),
                    variant_index: 1,
                    payload: None,
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("missing option payload must be rejected");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(error.message.contains("requires a `i32` payload"));
    }

    #[test]
    fn rejects_mem_copy_into_read_only_slice() {
        let mut module = module_with_terminator(Terminator::Return {
            source: None,
            value: Some(Operand::Const(Constant::Int(0))),
        });
        let slice_ty = Type::Slice {
            element: Arc::new(Type::U8),
            zero_terminated: false,
            mutable: false,
            gc_managed: false,
            allocator: None,
        };
        module.functions[0].locals.extend([
            Local {
                name: "dst".to_string(),
                definition_span: None,
                ty: slice_ty.clone(),
                mutable: false,
            },
            Local {
                name: "src".to_string(),
                definition_span: None,
                ty: slice_ty,
                mutable: false,
            },
        ]);
        module.functions[0].blocks[0]
            .statements
            .push(Statement::Eval {
                source: SourceInfo {
                    span: Span::new(12, 20),
                },
                value: Rvalue::MemCopy {
                    source: SourceInfo {
                        span: Span::new(12, 20),
                    },
                    dst: Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    }),
                    src: Operand::Copy(Place {
                        local: LocalId(1),
                        projections: PlaceProjections::new(),
                    }),
                    count: None,
                },
            });

        let Err(error) = validate_mir(&module) else {
            panic!("read-only copy target must be rejected");
        };
        assert_eq!(error.span, Some(Span::new(12, 20)));
        assert!(
            error
                .message
                .contains("destination must be a mutable slice")
        );
    }
}
