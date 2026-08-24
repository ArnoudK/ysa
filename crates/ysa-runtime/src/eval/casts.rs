use ysa_diagnostics::Span;
use ysa_mir::{CastKind, MirModule};
use ysa_sema::Type;

use crate::types::{RuntimeError, RuntimePointer, RuntimeValue};

use crate::eval::display_type;

pub(super) fn eval_cast(
    module: &MirModule,
    span: Span,
    kind: CastKind,
    target_ty: &Type,
    value_ty: &Type,
    value: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    match kind {
        CastKind::Int => return eval_int_cast(module, span, target_ty, &value),
        CastKind::Truncate => return eval_truncate(module, span, target_ty, &value),
        CastKind::CVarArg => return Ok(eval_c_var_arg(target_ty, value)),
        CastKind::Ptr => {}
    }
    match (target_ty, value_ty, value) {
        (target, actual, value) if target == actual => Ok(value),
        (Type::UnknownArray { .. }, Type::Slice { .. }, RuntimeValue::Slice(slice)) => {
            Ok(RuntimeValue::Pointer(match slice.allocation {
                Some(allocation) => RuntimePointer::Heap {
                    allocation,
                    element_index: slice.offset,
                    projections: Vec::new(),
                },
                None => RuntimePointer::Dangling,
            }))
        }
        (Type::Pointer { .. }, Type::Pointer { .. }, value)
        | (Type::Pointer { .. }, Type::UnknownArray { .. }, value)
        | (Type::UnknownArray { .. }, Type::Pointer { .. }, value)
        | (Type::Slice { .. }, Type::Slice { .. }, value)
        | (Type::UnknownArray { .. }, Type::UnknownArray { .. }, value) => Ok(value),
        (target, actual, _) => Err(RuntimeError::message(
            format!(
                "runtime @ptrCast conversion from `{}` to `{}` is not implemented",
                display_type(actual),
                display_type(target)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn eval_c_var_arg(target_ty: &Type, value: RuntimeValue) -> RuntimeValue {
    match (target_ty, value) {
        (Type::I32, RuntimeValue::Bool(value)) => RuntimeValue::Int(i64::from(value)),
        (Type::I32, RuntimeValue::Int(value)) => RuntimeValue::Int(value),
        (Type::F64, RuntimeValue::F32(bits)) => {
            RuntimeValue::F64(f64::from(f32::from_bits(bits)).to_bits())
        }
        (_, value) => value,
    }
}

fn eval_int_cast(
    module: &MirModule,
    span: Span,
    target_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            "@intCast requires an integer value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    if !int_value_fits_type(*value, target_ty) {
        return Err(RuntimeError::message(
            "@intCast value out of range",
            module.source_path.clone(),
            Some(span),
        ));
    }
    Ok(RuntimeValue::Int(*value))
}

fn eval_truncate(
    module: &MirModule,
    span: Span,
    target_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            "@truncate requires an integer value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let value = *value;
    let Some(bits) = int_type_bits(target_ty) else {
        return Err(RuntimeError::message(
            "@truncate requires an integer target type",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let mask = if bits == 64 {
        u64::MAX
    } else {
        (1_u64 << bits) - 1
    };
    let truncated = value.cast_unsigned() & mask;
    if int_type_is_signed(target_ty) && bits < 64 {
        let sign_bit = 1_u64 << (bits - 1);
        if truncated & sign_bit != 0 {
            return Ok(RuntimeValue::Int((truncated | (!mask)).cast_signed()));
        }
    }
    Ok(RuntimeValue::Int(truncated.cast_signed()))
}

fn int_type_bits(ty: &Type) -> Option<u32> {
    match ty {
        Type::I8 | Type::U8 => Some(8),
        Type::I16 | Type::U16 => Some(16),
        Type::I32 | Type::U32 => Some(32),
        Type::I64 | Type::U64 | Type::USize | Type::ISize | Type::ConstInt => Some(64),
        _ => None,
    }
}

fn int_type_is_signed(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ISize | Type::ConstInt
    )
}

fn int_value_fits_type(value: i64, ty: &Type) -> bool {
    match ty {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 | Type::ConstInt => true,
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 | Type::USize => value >= 0,
        _ => false,
    }
}
