//! variant evaluation.
use super::aggregate_shape;
use super::{display_type, eval_operand};
use crate::place::coerce_runtime_value;
use crate::state::RuntimeState;
use crate::types::{RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeSlice, RuntimeValue};
use ysa_diagnostics::Span;
use ysa_mir::{MirModule, Operand};
use ysa_sema::Type;
pub(super) fn eval_variant_rvalue(
    module: &MirModule,
    span: Span,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Aggregate(aggregate) => eval_tag_variant_rvalue(
            module,
            span,
            aggregate,
            variant_index,
            payload,
            frame,
            state,
        ),
        Type::Option(inner) => match (variant_index, payload) {
            (0, None) => Ok(RuntimeValue::Option(None)),
            (1, Some(payload)) => Ok(RuntimeValue::Option(Some(Box::new(coerce_runtime_value(
                eval_operand(module, payload, frame, state)?,
                inner,
                state.source_path(module, frame).map(str::to_owned),
                Some(span),
            )?)))),
            (0, Some(_)) => Err(RuntimeError::message(
                "runtime none variant cannot carry a payload",
                state.source_path(module, frame).map(str::to_owned),
                Some(span),
            )),
            (1, None) => Err(RuntimeError::message(
                "runtime some variant requires a payload",
                state.source_path(module, frame).map(str::to_owned),
                Some(span),
            )),
            _ => Err(RuntimeError::message(
                "runtime option variant index out of bounds",
                state.source_path(module, frame).map(str::to_owned),
                Some(span),
            )),
        },
        Type::ErrorUnion { error, payload: ok } => {
            let mut values = Vec::with_capacity(3);
            values.push(RuntimeValue::Bool(variant_index != 0));
            values.push(default_runtime_value_for_type(module, error)?);
            values.push(default_runtime_value_for_type(module, ok)?);
            match (variant_index, payload) {
                (0, Some(payload)) => {
                    values[1] = coerce_runtime_value(
                        eval_operand(module, payload, frame, state)?,
                        error,
                        state.source_path(module, frame).map(str::to_owned),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (1, Some(payload)) => {
                    values[2] = coerce_runtime_value(
                        eval_operand(module, payload, frame, state)?,
                        ok,
                        state.source_path(module, frame).map(str::to_owned),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (1, None) if ok.as_ref() == &Type::Unit => Ok(RuntimeValue::Struct(values)),
                (0 | 1, None) => Err(RuntimeError::message(
                    "runtime error union variant requires a payload",
                    state.source_path(module, frame).map(str::to_owned),
                    Some(span),
                )),
                _ => Err(RuntimeError::message(
                    "runtime error union variant index out of bounds",
                    state.source_path(module, frame).map(str::to_owned),
                    Some(span),
                )),
            }
        }
        _ => Err(RuntimeError::message(
            format!(
                "runtime variant rvalue requires a variant type, got `{}`",
                display_type(ty)
            ),
            state.source_path(module, frame).map(str::to_owned),
            Some(span),
        )),
    }
}

pub(super) fn eval_tag_variant_rvalue(
    module: &MirModule,
    span: Span,
    aggregate: &ysa_sema::AggregateType,
    variant_index: u32,
    payload: Option<&Operand>,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime aggregate shape missing for `{}`", aggregate.name),
            state.source_path(module, frame).map(str::to_owned),
            Some(span),
        )
    })?;
    let payload_slot = 1 + (variant_index as usize);
    let payload_ty = shape.field_types.get(payload_slot).ok_or_else(|| {
        RuntimeError::message(
            format!(
                "runtime tag payload slot out of bounds for `{}`",
                aggregate.name
            ),
            state.source_path(module, frame).map(str::to_owned),
            Some(span),
        )
    })?;
    let mut values = Vec::with_capacity(shape.field_types.len());
    values.push(RuntimeValue::Int(i64::from(variant_index)));
    for field_ty in shape.field_types.iter().skip(1) {
        values.push(default_runtime_value_for_type(module, field_ty)?);
    }
    if let Some(payload) = payload {
        values[payload_slot] = coerce_runtime_value(
            eval_operand(module, payload, frame, state)?,
            payload_ty,
            state.source_path(module, frame).map(str::to_owned),
            Some(span),
        )?;
    }
    Ok(RuntimeValue::Struct(values))
}

pub(super) fn default_runtime_value_for_type(
    module: &MirModule,
    ty: &Type,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Bool => Ok(RuntimeValue::Bool(false)),
        Type::F32 => Ok(RuntimeValue::F32(0.0f32.to_bits())),
        Type::F64 => Ok(RuntimeValue::F64(0.0f64.to_bits())),
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::ISize
        | Type::Flags { .. }
        | Type::ConstInt => Ok(RuntimeValue::Int(0)),
        Type::String => Ok(RuntimeValue::String(String::new())),
        Type::Slice { .. } => Ok(RuntimeValue::Slice(RuntimeSlice {
            pointer: RuntimePointer::Dangling,
            len: 0,
        })),
        Type::Pointer { .. } | Type::UnknownArray { .. } => {
            Ok(RuntimeValue::Pointer(RuntimePointer::Dangling))
        }
        Type::FixedArray { element, len } => {
            let capacity = usize::try_from(*len).map_err(|_| {
                RuntimeError::message(
                    "runtime fixed-array length does not fit the host address space",
                    module.source_path.clone(),
                    None,
                )
            })?;
            let mut values = Vec::with_capacity(capacity);
            for _ in 0..*len {
                values.push(default_runtime_value_for_type(module, element)?);
            }
            Ok(RuntimeValue::Struct(values))
        }
        Type::Aggregate(aggregate) => {
            let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime aggregate shape missing for `{}`", aggregate.name),
                    module.source_path.clone(),
                    None,
                )
            })?;
            let mut fields = Vec::with_capacity(shape.field_types.len());
            for field_ty in &shape.field_types {
                fields.push(default_runtime_value_for_type(module, field_ty)?);
            }
            Ok(RuntimeValue::Struct(fields))
        }
        Type::Option(_) => Ok(RuntimeValue::Option(None)),
        Type::ErrorUnion { error, payload } => Ok(RuntimeValue::Struct(vec![
            RuntimeValue::Bool(false),
            default_runtime_value_for_type(module, error)?,
            default_runtime_value_for_type(module, payload)?,
        ])),
        Type::Atomic(inner) => default_runtime_value_for_type(module, inner),
        Type::Unit => Ok(RuntimeValue::Unit),
        Type::Type
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
        | Type::Proc { .. }
        | Type::DynamicProtocol(_)
        | Type::Module(_)
        | Type::Unknown
        | Type::ConstFloat => Err(RuntimeError::message(
            format!(
                "runtime default value for `{}` is not implemented",
                display_type(ty)
            ),
            module.source_path.clone(),
            None,
        )),
    }
}
