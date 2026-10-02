//! slices evaluation.
use super::rvalue::invalid_rvalue_category;
use super::value_types::eval_string_pointer_index;
use super::{display_type, runtime_effective_type};
use crate::heap::RuntimeState;
use crate::place::{coerce_runtime_value, eval_place};
use crate::types::{
    RuntimeAllocationId, RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeSlice, RuntimeValue,
};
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
            match ptr {
                RuntimeValue::Null if len == 0 => Ok(RuntimeValue::Slice(RuntimeSlice {
                    allocation: None,
                    offset: 0,
                    len: 0,
                })),
                RuntimeValue::Pointer(RuntimePointer::Heap {
                    allocation,
                    element_index,
                    projections,
                }) => {
                    if !projections.is_empty()
                        || state.heap.allocation(allocation).is_none_or(|storage| {
                            element_index
                                .checked_add(len)
                                .is_none_or(|end| end > storage.elements.len())
                        })
                    {
                        return Err(RuntimeError::message(
                            "runtime slice length exceeds its allocation",
                            module.source_path.clone(),
                            Some(source.span),
                        ));
                    }
                    Ok(RuntimeValue::Slice(RuntimeSlice {
                        allocation: Some(allocation),
                        offset: element_index,
                        len,
                    }))
                }
                _ => Err(RuntimeError::message(
                    "runtime slice construction requires a flat heap pointer, or null with zero length",
                    module.source_path.clone(),
                    Some(source.span),
                )),
            }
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

pub(super) fn require_slice_allocation(
    module: &MirModule,
    span: Span,
    slice: &RuntimeSlice,
    message: &'static str,
) -> Result<RuntimeAllocationId, RuntimeError> {
    slice
        .allocation
        .ok_or_else(|| RuntimeError::message(message, module.source_path.clone(), Some(span)))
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
        Operand::Const(Constant::Allocator(value)) => Ok(RuntimeValue::Allocator(*value)),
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
        (RuntimeValue::Allocator(lhs), Constant::Allocator(rhs)) => lhs == rhs,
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
    module: &MirModule,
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
                    module.source_path.clone(),
                    Some(span),
                ));
            }
        },
        (
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ISize | Type::ConstInt,
            RuntimeValue::Int(lhs),
            RuntimeValue::Int(rhs),
        ) => match op {
            CompareOp::Lt => lhs < rhs,
            CompareOp::Le => lhs <= rhs,
            CompareOp::Eq => lhs == rhs,
            CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                return Err(RuntimeError::message(
                    "runtime float comparison op received integer operands",
                    module.source_path.clone(),
                    Some(span),
                ));
            }
        },
        (
            Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::USize,
            RuntimeValue::Int(lhs),
            RuntimeValue::Int(rhs),
        ) => eval_unsigned_compare(module, span, op, lhs, rhs)?,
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
                        module.source_path.clone(),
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
                        module.source_path.clone(),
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
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    Ok(RuntimeValue::Bool(result))
}

fn eval_unsigned_compare(
    module: &MirModule,
    span: Span,
    op: CompareOp,
    lhs: i64,
    rhs: i64,
) -> Result<bool, RuntimeError> {
    let negative = || {
        RuntimeError::message(
            "runtime unsigned comparison received a negative value",
            module.source_path.clone(),
            Some(span),
        )
    };
    let lhs = u64::try_from(lhs).map_err(|_| negative())?;
    let rhs = u64::try_from(rhs).map_err(|_| negative())?;
    match op {
        CompareOp::Lt => Ok(lhs < rhs),
        CompareOp::Le => Ok(lhs <= rhs),
        CompareOp::Eq => Ok(lhs == rhs),
        CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => Err(RuntimeError::message(
            "runtime float comparison op received integer operands",
            module.source_path.clone(),
            Some(span),
        )),
    }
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
            let allocation = slice.allocation.ok_or_else(|| {
                RuntimeError::message(
                    "runtime slice has no backing allocation",
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            state
                .heap
                .allocation(allocation)
                .and_then(|allocation| allocation.elements.get(slice.offset + index))
                .cloned()
                .ok_or_else(|| {
                    RuntimeError::message(
                        "runtime slice index out of bounds",
                        module.source_path.clone(),
                        Some(span),
                    )
                })?
        }
        RuntimeValue::Pointer(RuntimePointer::Heap {
            allocation,
            element_index,
            projections,
        }) if projections.is_empty() => state
            .heap
            .allocation(allocation)
            .and_then(|allocation| allocation.elements.get(element_index + index))
            .cloned()
            .ok_or_else(|| {
                RuntimeError::message(
                    "runtime unknown-length array index out of bounds",
                    module.source_path.clone(),
                    Some(span),
                )
            })?,
        RuntimeValue::Pointer(RuntimePointer::Dangling) => {
            return Err(RuntimeError::message(
                "runtime indexing on dangling unknown-length array",
                module.source_path.clone(),
                Some(span),
            ));
        }
        RuntimeValue::Pointer(RuntimePointer::String { bytes, byte_index }) => {
            eval_string_pointer_index(module, span, &bytes, byte_index, index)?
        }
        RuntimeValue::Pointer(RuntimePointer::Frame { .. } | RuntimePointer::Heap { .. }) => {
            return Err(RuntimeError::message(
                "runtime unknown-length array indexing requires a flat heap pointer",
                module.source_path.clone(),
                Some(span),
            ));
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
        allocation: slice.allocation,
        offset: slice.offset + start,
        len: end - start,
    }))
}

#[derive(Clone, Copy)]
pub(super) struct RuntimeAllocRequest<'a> {
    pub(super) span: Span,
    pub(super) allocator_value: &'a RuntimeValue,
    pub(super) result_ty: &'a Type,
    pub(super) element_ty: &'a Type,
    pub(super) count: &'a RuntimeValue,
    pub(super) frame: RuntimeFrameId,
}
