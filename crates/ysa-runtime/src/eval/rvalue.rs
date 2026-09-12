//! rvalue evaluation.
use super::aggregate_shape;
use super::allocation::{
    RuntimeAllocRequest, eval_alloc, eval_collect, eval_free, eval_mem_copy, eval_mem_set,
    eval_realloc,
};
use super::atomic::eval_atomic_rvalue;
use super::calls::eval_call_rvalue;
use super::casts::eval_cast;
use super::protocol::eval_protocol_object;
use super::slices::{eval_compare, eval_slice_rvalue};
use super::variant::eval_variant_rvalue;
use super::{eval_operand, runtime_effective_type};
use crate::arithmetic::eval_binary;
use crate::eval::gc_threads;
use crate::heap::RuntimeState;
use crate::place::{address_of_place, coerce_runtime_value};
use crate::types::{RuntimeError, RuntimeFrameId, RuntimeValue};
use ysa_mir::{MirModule, Rvalue};
use ysa_sema::{AllocatorKind, Type};
pub(super) fn eval_rvalue(
    module: &MirModule,
    function_source_path: Option<&str>,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Assert {
            condition,
            info,
            source,
        } => super::assertion::eval_assertion(module, condition, info, source.span, frame, state),
        Rvalue::Use { .. } | Rvalue::Binary { .. } | Rvalue::Compare { .. } => {
            eval_scalar_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => eval_atomic_rvalue(module, value, frame, state),
        Rvalue::AggregateStruct { .. }
        | Rvalue::Variant { .. }
        | Rvalue::AddressOf { .. }
        | Rvalue::Cast { .. }
        | Rvalue::Not { .. } => eval_aggregate_rvalue(module, value, frame, expected_ty, state),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } | Rvalue::GcAllocator { .. } => {
            eval_gc_rvalue(module, value, frame, state)
        }
        Rvalue::Alloc { .. }
        | Rvalue::Collect { .. }
        | Rvalue::Realloc { .. }
        | Rvalue::Free { .. } => eval_allocation_rvalue(module, value, frame, expected_ty, state),
        Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => {
            eval_memory_rvalue(module, value, frame, state)
        }
        // Volatile accesses target device or signal-shared storage that the
        // MIR runtime does not model; they are native-code only.
        Rvalue::VolatileLoad { .. } | Rvalue::VolatileStore { .. } => Err(RuntimeError::message(
            "@volatileLoad/@volatileStore cannot run in the MIR runtime; build natively instead",
            module.source_path.clone(),
            Some(value.source().span),
        )),
        Rvalue::Call { .. } | Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. } => {
            eval_call_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::Closure {
            function,
            environment,
            ..
        } => {
            let RuntimeValue::Pointer(environment) =
                eval_operand(module, environment, frame, state)?
            else {
                return Err(RuntimeError::message(
                    "closure environment did not evaluate to a pointer",
                    module.source_path.clone(),
                    Some(value.source().span),
                ));
            };
            Ok(RuntimeValue::Closure {
                function: *function,
                environment,
            })
        }
        Rvalue::ProtocolObject { .. } => eval_protocol_object(module, value, frame, state),
        Rvalue::GcSpawn { .. } => gc_threads::eval_gc_spawn(function_source_path, value),
        Rvalue::GcJoin { .. } => gc_threads::eval_gc_join(function_source_path, value),
        Rvalue::SliceIndex { .. } | Rvalue::SliceRange { .. } => {
            eval_slice_rvalue(module, value, frame, expected_ty, state)
        }
    }
}

pub(crate) fn invalid_rvalue_category(
    module: &MirModule,
    value: &Rvalue,
    category: &'static str,
) -> RuntimeError {
    RuntimeError::message(
        format!("invalid MIR: {category} evaluator received an incompatible rvalue"),
        module.source_path.clone(),
        Some(value.source().span),
    )
}

fn eval_scalar_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Use {
            operand,
            ty,
            source,
        } => {
            let value = eval_operand(module, operand, frame, state)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            coerce_runtime_value(
                value,
                effective_ty,
                module.source_path.clone(),
                Some(source.span),
            )
        }
        Rvalue::Binary {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => {
            let lhs = eval_operand(module, lhs, frame, state)?;
            let rhs = eval_operand(module, rhs, frame, state)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            eval_binary(module, source.span, effective_ty, *op, lhs, rhs)
        }
        Rvalue::Compare {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => {
            let lhs = eval_operand(module, lhs, frame, state)?;
            let rhs = eval_operand(module, rhs, frame, state)?;
            eval_compare(module, source.span, ty, *op, lhs, rhs)
        }
        _ => Err(invalid_rvalue_category(module, value, "scalar")),
    }
}

fn eval_aggregate_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::AggregateStruct { .. } => {
            eval_aggregate_struct_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload,
        } => eval_variant_rvalue(
            module,
            source.span,
            runtime_effective_type(ty, expected_ty),
            *variant_index,
            payload.as_ref(),
            frame,
            state,
        ),
        Rvalue::AddressOf { source, place, .. } => Ok(RuntimeValue::Pointer(address_of_place(
            module,
            place,
            frame,
            state,
            module.source_path.clone(),
            Some(source.span),
        )?)),
        Rvalue::Cast {
            source,
            kind,
            ty,
            source_ty,
            value,
        } => {
            let value = eval_operand(module, value, frame, state)?;
            eval_cast(module, source.span, *kind, ty, source_ty, value)
        }
        Rvalue::Not { source, operand } => {
            let RuntimeValue::Bool(value) = eval_operand(module, operand, frame, state)? else {
                return Err(RuntimeError::message(
                    "runtime logical `not` requires a bool operand",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            };
            Ok(RuntimeValue::Bool(!value))
        }
        _ => Err(invalid_rvalue_category(module, value, "aggregate")),
    }
}

fn eval_aggregate_struct_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::AggregateStruct { source, ty, fields } = value else {
        return Err(invalid_rvalue_category(module, value, "aggregate struct"));
    };
    if let Type::FixedArray { element, len } = runtime_effective_type(ty, expected_ty) {
        if u64::try_from(fields.len()).ok() != Some(*len) {
            return Err(RuntimeError::message(
                format!(
                    "runtime fixed array element count mismatch: expected {}, got {}",
                    len,
                    fields.len()
                ),
                module.source_path.clone(),
                Some(source.span),
            ));
        }
        let mut values = Vec::with_capacity(fields.len());
        for operand in fields {
            let value = eval_operand(module, operand, frame, state)?;
            values.push(coerce_runtime_value(
                value,
                element,
                module.source_path.clone(),
                Some(source.span),
            )?);
        }
        return Ok(RuntimeValue::Struct(values));
    }

    let Type::Aggregate(aggregate) = runtime_effective_type(ty, expected_ty) else {
        return Err(RuntimeError::message(
            "runtime aggregate rvalue requires a struct type",
            module.source_path.clone(),
            Some(source.span),
        ));
    };
    let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime struct shape missing for `{}`", aggregate.name),
            module.source_path.clone(),
            Some(source.span),
        )
    })?;
    if shape.kind == ysa_mir::MirAggregateKind::Union {
        return eval_union_literal(module, value, &shape.field_types, frame, state);
    }
    if shape.field_types.len() != fields.len() {
        return Err(RuntimeError::message(
            format!(
                "runtime aggregate field count mismatch for `{}`: expected {}, got {}",
                aggregate.name,
                shape.field_types.len(),
                fields.len()
            ),
            module.source_path.clone(),
            Some(source.span),
        ));
    }
    let mut values = Vec::with_capacity(fields.len());
    for (operand, field_ty) in fields.iter().zip(&shape.field_types) {
        let value = eval_operand(module, operand, frame, state)?;
        values.push(coerce_runtime_value(
            value,
            field_ty,
            module.source_path.clone(),
            Some(source.span),
        )?);
    }
    Ok(RuntimeValue::Struct(values))
}

/// Evaluates a union value literal: the single initializing member encodes
/// into overlapping storage, zero-padded beyond its width.
fn eval_union_literal(
    module: &MirModule,
    value: &Rvalue,
    member_types: &[Type],
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    // Member types are only used for validation reporting; encoding relies on
    // the operand's self-describing runtime value.
    let _ = member_types;
    let Rvalue::AggregateStruct { source, fields, .. } = value else {
        return Err(invalid_rvalue_category(module, value, "union literal"));
    };
    if fields.len() != 1 {
        return Err(RuntimeError::message(
            format!(
                "runtime union literal must carry exactly one member operand, found {}",
                fields.len()
            ),
            module.source_path.clone(),
            Some(source.span),
        ));
    }
    let member_value = eval_operand(module, &fields[0], frame, state)?;
    // Integer values already carry their exact bit pattern in the low bits;
    // reads mask to the accessed member width, so no member metadata is
    // needed here. Self-describing scalars encode through their own type.
    let bits = match &member_value {
        RuntimeValue::Int(raw) => *raw,
        RuntimeValue::Bool(_) => {
            crate::union::scalar_to_bits(&member_value, &Type::Bool, None, Some(source.span))?
        }
        RuntimeValue::F32(_) => {
            crate::union::scalar_to_bits(&member_value, &Type::F32, None, Some(source.span))?
        }
        RuntimeValue::F64(_) => {
            crate::union::scalar_to_bits(&member_value, &Type::F64, None, Some(source.span))?
        }
        _ => {
            return Err(RuntimeError::message(
                "runtime union member must be scalar plain data",
                module.source_path.clone(),
                Some(source.span),
            ));
        }
    };
    Ok(RuntimeValue::Union { bits })
}

fn eval_gc_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::GcEnable { .. } => {
            state.set_frame_gc_enabled(frame, true)?;
            Ok(RuntimeValue::Unit)
        }
        Rvalue::InitGc { .. } => {
            state.set_frame_gc_enabled(frame, true)?;
            Ok(RuntimeValue::Gc)
        }
        Rvalue::GcAllocator { gc, .. } => {
            let gc = eval_operand(module, gc, frame, state)?;
            match gc {
                RuntimeValue::Gc => Ok(RuntimeValue::Allocator(AllocatorKind::Gc)),
                _ => Err(RuntimeError::message(
                    "runtime `GC.allocator()` requires a GC value",
                    module.source_path.clone(),
                    None,
                )),
            }
        }
        _ => Err(invalid_rvalue_category(module, value, "GC")),
    }
}

fn eval_allocation_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Alloc {
            source,
            allocator_value,
            ty,
            element_ty,
            count,
        } => {
            let allocator_value = eval_operand(module, allocator_value, frame, state)?;
            let count = eval_operand(module, count, frame, state)?;
            eval_alloc(
                module,
                RuntimeAllocRequest {
                    span: source.span,
                    allocator_value: &allocator_value,
                    result_ty: runtime_effective_type(ty, expected_ty),
                    element_ty,
                    count: &count,
                    frame,
                },
                state,
            )
        }
        Rvalue::Collect { source, gc } => {
            let gc = eval_operand(module, gc, frame, state)?;
            eval_collect(module, source.span, &gc, state)
        }
        Rvalue::Realloc {
            source,
            allocator_value,
            ty,
            value,
            count,
        } => {
            let allocator_value = eval_operand(module, allocator_value, frame, state)?;
            let value = eval_operand(module, value, frame, state)?;
            let count = eval_operand(module, count, frame, state)?;
            eval_realloc(
                module,
                source.span,
                &allocator_value,
                runtime_effective_type(ty, expected_ty),
                value,
                &count,
                state,
            )
        }
        Rvalue::Free {
            source,
            allocator_value,
            value,
        } => {
            let allocator_value = eval_operand(module, allocator_value, frame, state)?;
            let value = eval_operand(module, value, frame, state)?;
            eval_free(module, source.span, &allocator_value, &value, state)
        }
        _ => Err(invalid_rvalue_category(module, value, "allocation")),
    }
}

fn eval_memory_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::MemCopy {
            source,
            dst,
            src,
            count,
        } => {
            let dst = eval_operand(module, dst, frame, state)?;
            let src = eval_operand(module, src, frame, state)?;
            let count = count
                .as_ref()
                .map(|count| eval_operand(module, count, frame, state))
                .transpose()?;
            eval_mem_copy(module, source.span, dst, src, count, state)
        }
        Rvalue::MemSet { source, dst, value } => {
            let dst = eval_operand(module, dst, frame, state)?;
            let value = eval_operand(module, value, frame, state)?;
            eval_mem_set(module, source.span, dst, &value, state)
        }
        _ => Err(invalid_rvalue_category(module, value, "memory")),
    }
}
