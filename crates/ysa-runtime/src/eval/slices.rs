//! slices evaluation.
use super::rvalue::invalid_rvalue_category;
use super::{display_type, runtime_effective_type};
use crate::place::{coerce_runtime_value, eval_place};
use crate::state::RuntimeState;
use crate::types::{RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeSlice, RuntimeValue};
use ysa_diagnostics::Span;
use ysa_mir::{CompareOp, Constant, MirModule, Operand, Rvalue};
use ysa_sema::Type;
pub(super) fn eval_slice_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::SliceIndex {
            source,
            element_ty,
            slice,
            index,
        } => {
            let slice = eval_operand(module, slice, frame, state)?;
            let index = eval_operand(module, index, frame, state)?;
            eval_slice_index(
                module,
                source.span,
                element_ty,
                slice,
                &index,
                expected_ty,
                state,
            )
        }
        Rvalue::SliceFromPtr {
            source, ptr, len, ..
        } => {
            let ptr = eval_operand(module, ptr, frame, state)?;
            let len = eval_operand(module, len, frame, state)?;
            let len = runtime_usize(
                module,
                source.span,
                &len,
                "runtime slice construction requires an integer length",
                "runtime slice length must be non-negative",
            )?;
            let pointer = match ptr {
                RuntimeValue::Null => RuntimePointer::Dangling,
                RuntimeValue::Pointer(pointer) => pointer,
                _ => {
                    return Err(RuntimeError::message(
                        "runtime slice construction requires a pointer",
                        state.source_path(module, frame).map(str::to_owned),
                        Some(source.span),
                    ));
                }
            };
            let region = crate::sequence::region(module, &pointer, state)?;
            if len > region.remaining() {
                return Err(RuntimeError::message(
                    "runtime slice length exceeds its allocation",
                    state.source_path(module, frame).map(str::to_owned),
                    Some(source.span),
                ));
            }
            Ok(RuntimeValue::Slice(RuntimeSlice { pointer, len }))
        }
        Rvalue::SliceRange {
            source,
            slice,
            start,
            end,
            ..
        } => {
            let slice = eval_operand(module, slice, frame, state)?;
            let start = eval_operand(module, start, frame, state)?;
            let end = end
                .as_ref()
                .map(|end| eval_operand(module, end, frame, state))
                .transpose()?;
            eval_slice_range(module, source.span, slice, &start, end.as_ref())
        }
        _ => Err(invalid_rvalue_category(module, value, "slice")),
    }
}

pub(super) fn runtime_usize(
    module: &MirModule,
    span: Span,
    value: &RuntimeValue,
    integer_message: &'static str,
    negative_message: &'static str,
) -> Result<usize, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            integer_message,
            module.source_path.clone(),
            Some(span),
        ));
    };
    usize::try_from(*value).map_err(|_| {
        RuntimeError::message(negative_message, module.source_path.clone(), Some(span))
    })
}

pub(super) fn require_slice_value(
    module: &MirModule,
    span: Span,
    value: RuntimeValue,
    message: &'static str,
) -> Result<RuntimeSlice, RuntimeError> {
    let RuntimeValue::Slice(slice) = value else {
        return Err(RuntimeError::message(
            message,
            module.source_path.clone(),
            Some(span),
        ));
    };
    Ok(slice)
}

pub(crate) fn eval_operand(
    module: &MirModule,
    operand: &Operand,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match operand {
        Operand::Const(Constant::Int(value)) => Ok(RuntimeValue::Int(*value)),
        Operand::Const(Constant::F32(value)) => Ok(RuntimeValue::F32(*value)),
        Operand::Const(Constant::F64(value)) => Ok(RuntimeValue::F64(*value)),
        Operand::Const(Constant::Bool(value)) => Ok(RuntimeValue::Bool(*value)),
        Operand::Const(Constant::String(value)) => Ok(RuntimeValue::String(value.clone())),
        Operand::Const(Constant::Null(_)) => Ok(RuntimeValue::Null),
        Operand::Const(Constant::ProcRef { function, .. }) => Ok(RuntimeValue::ProcRef(*function)),
        Operand::Copy(place) => eval_place(module, place, frame, state),
    }
}

pub(super) fn runtime_value_matches_constant(value: &RuntimeValue, constant: &Constant) -> bool {
    match (value, constant) {
        (RuntimeValue::Int(lhs), Constant::Int(rhs)) => *lhs == *rhs,
        (RuntimeValue::F32(lhs), Constant::F32(rhs)) => *lhs == *rhs,
        (RuntimeValue::F64(lhs), Constant::F64(rhs)) => *lhs == *rhs,
        (RuntimeValue::Bool(lhs), Constant::Bool(rhs)) => *lhs == *rhs,
        (RuntimeValue::String(lhs), Constant::String(rhs)) => lhs == rhs,
        (RuntimeValue::Null, Constant::Null(_)) => true,
        (RuntimeValue::ProcRef(lhs), Constant::ProcRef { function, .. }) => lhs == function,
        _ => false,
    }
}

#[expect(
    clippy::float_cmp,
    reason = "runtime floating-point equality implements YSA's exact IEEE equality semantics"
)]
pub(super) fn eval_compare(
    source_path: Option<&str>,
    span: Span,
    ty: &Type,
    op: CompareOp,
    lhs: RuntimeValue,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let result = match (ty, lhs, rhs) {
        (Type::Pointer { .. } | Type::UnknownArray { .. }, left, right) if op == CompareOp::Eq => {
            left == right
        }
        (Type::Bool, RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => match op {
            CompareOp::Eq => lhs == rhs,
            other => {
                return Err(RuntimeError::message(
                    format!("runtime boolean comparison `{other:?}` is not implemented"),
                    source_path.map(str::to_owned),
                    Some(span),
                ));
            }
        },
        (ty, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs))
            if ysa_sema::integer::layout(ty).is_some() =>
        {
            let op = match op {
                CompareOp::Eq => ysa_sema::CompareOp::Eq,
                CompareOp::Lt => ysa_sema::CompareOp::Lt,
                CompareOp::Le => ysa_sema::CompareOp::Le,
                _ => {
                    return Err(RuntimeError::message(
                        "runtime float comparison op received integer operands",
                        source_path.map(str::to_owned),
                        Some(span),
                    ));
                }
            };
            ysa_sema::integer::compare(ty, op, lhs, rhs).map_err(|error| {
                RuntimeError::message(
                    format!("invalid runtime integer comparison: {error:?}"),
                    source_path.map(str::to_owned),
                    Some(span),
                )
            })?
        }
        (Type::Flags { .. }, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs))
            if matches!(op, CompareOp::Eq) =>
        {
            lhs == rhs
        }
        (Type::F32, RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
            let lhs = f32::from_bits(lhs);
            let rhs = f32::from_bits(rhs);
            match op {
                CompareOp::FloatLt => lhs < rhs,
                CompareOp::FloatLe => lhs <= rhs,
                CompareOp::FloatEq => lhs == rhs,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    return Err(RuntimeError::message(
                        "runtime plain comparison op received float operands",
                        source_path.map(str::to_owned),
                        Some(span),
                    ));
                }
            }
        }
        (Type::F64, RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
            let lhs = f64::from_bits(lhs);
            let rhs = f64::from_bits(rhs);
            match op {
                CompareOp::FloatLt => lhs < rhs,
                CompareOp::FloatLe => lhs <= rhs,
                CompareOp::FloatEq => lhs == rhs,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    return Err(RuntimeError::message(
                        "runtime plain comparison op received float operands",
                        source_path.map(str::to_owned),
                        Some(span),
                    ));
                }
            }
        }
        _ => {
            return Err(RuntimeError::message(
                format!(
                    "runtime comparison for `{}` is not implemented yet",
                    display_type(ty)
                ),
                source_path.map(str::to_owned),
                Some(span),
            ));
        }
    };

    Ok(RuntimeValue::Bool(result))
}

fn eval_slice_index(
    module: &MirModule,
    span: Span,
    element_ty: &Type,
    slice: RuntimeValue,
    index: &RuntimeValue,
    expected_ty: Option<&Type>,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let index = runtime_usize(
        module,
        span,
        index,
        "runtime indexing requires an integer index",
        "runtime index must be non-negative",
    )?;

    let value = match slice {
        RuntimeValue::Slice(slice) => {
            if index >= slice.len {
                return Err(RuntimeError::message(
                    "runtime slice index out of bounds",
                    module.source_path.clone(),
                    Some(span),
                ));
            }
            let pointer = crate::sequence::region(module, &slice.pointer, state)?.element(index)?;
            crate::place::eval_pointer(
                module,
                &pointer,
                state,
                module.source_path.clone(),
                Some(span),
            )?
        }
        RuntimeValue::Pointer(pointer) => {
            let pointer = crate::sequence::region(module, &pointer, state)?.element(index)?;
            crate::place::eval_pointer(
                module,
                &pointer,
                state,
                module.source_path.clone(),
                Some(span),
            )?
        }
        RuntimeValue::Struct(values) => values.get(index).cloned().ok_or_else(|| {
            RuntimeError::message(
                "runtime fixed array index out of bounds",
                module.source_path.clone(),
                Some(span),
            )
        })?,
        _ => {
            return Err(RuntimeError::message(
                "runtime indexing requires a slice or unknown-length array value",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    coerce_runtime_value(
        value,
        runtime_effective_type(element_ty, expected_ty),
        module.source_path.clone(),
        Some(span),
    )
}

fn eval_slice_range(
    module: &MirModule,
    span: Span,
    slice: RuntimeValue,
    start: &RuntimeValue,
    end: Option<&RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    let slice = require_slice_value(
        module,
        span,
        slice,
        "runtime slice range requires a slice value",
    )?;
    let start = runtime_usize(
        module,
        span,
        start,
        "runtime slice range start requires an integer value",
        "runtime slice range start must be non-negative",
    )?;
    let end = match end {
        Some(end) => runtime_usize(
            module,
            span,
            end,
            "runtime slice range end requires an integer value",
            "runtime slice range end must be non-negative",
        )?,
        None => slice.len,
    };
    if start > end || end > slice.len {
        return Err(RuntimeError::message(
            "runtime slice range out of bounds",
            module.source_path.clone(),
            Some(span),
        ));
    }
    Ok(RuntimeValue::Slice(RuntimeSlice {
        pointer: crate::sequence::offset_pointer(slice.pointer, start)?,
        len: end - start,
    }))
}
