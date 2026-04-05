use ysa_diagnostics::Span;
use ysa_mir::MirModule;
use ysa_sema::{BinaryOp, Type};

use crate::{
    eval::display_type,
    types::{RuntimeError, RuntimeValue},
};

pub(crate) fn eval_binary(
    module: &MirModule,
    span: Span,
    ty: &Type,
    op: BinaryOp,
    lhs: RuntimeValue,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let (lhs, rhs) = match (lhs, rhs) {
        (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => (lhs, rhs),
        _ => {
            return Err(RuntimeError::message(
                "runtime binary operands must be integers for now",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    match ty {
        Type::I8 => eval_int_bin_i8(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::I16 => eval_int_bin_i16(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::I32 => eval_int_bin_i32(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::I64 | Type::ConstInt | Type::Isize => {
            eval_int_bin_i64(module, span, op, lhs, rhs).map(RuntimeValue::Int)
        }
        Type::U8 => eval_int_bin_u8(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::U16 => eval_int_bin_u16(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::U32 => eval_int_bin_u32(module, span, op, lhs, rhs)
            .map(|value| RuntimeValue::Int(i64::from(value))),
        Type::U64 | Type::Usize => eval_int_bin_u64(module, span, op, lhs, rhs)
            .and_then(|value| i64::try_from(value).map_err(|_| overflow_error(module, span, op)))
            .map(RuntimeValue::Int),
        _ => Err(RuntimeError::message(
            format!(
                "runtime execution for `{}` is not implemented yet",
                display_type(ty)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

pub(crate) fn overflow_error(module: &MirModule, span: Span, op: BinaryOp) -> RuntimeError {
    RuntimeError::overflow(op_name(op), module.source_path.clone(), Some(span))
}

pub(crate) fn divide_by_zero_error(module: &MirModule, span: Span, op: BinaryOp) -> RuntimeError {
    RuntimeError::divide_by_zero(op_name(op), module.source_path.clone(), Some(span))
}

fn op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::AddWrap => "+%",
        BinaryOp::SubWrap => "-%",
        BinaryOp::MulWrap => "*%",
        BinaryOp::BitAnd => "bAnd",
        BinaryOp::BitOr => "bOr",
        BinaryOp::BitXor => "bXor",
        BinaryOp::BitShl => "bShl",
        BinaryOp::BitShr => "bShr",
        BinaryOp::BitRotL => "bRotL",
        BinaryOp::BitRotR => "bRotR",
    }
}

macro_rules! impl_int_bin {
    ($name:ident, $ty:ty) => {
        fn $name(
            module: &MirModule,
            span: Span,
            op: BinaryOp,
            lhs: i64,
            rhs: i64,
        ) -> Result<$ty, RuntimeError> {
            let lhs = <$ty>::try_from(lhs).map_err(|_| overflow_error(module, span, op))?;
            let rhs = <$ty>::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
            match op {
                BinaryOp::Add => lhs
                    .checked_add(rhs)
                    .ok_or_else(|| overflow_error(module, span, op)),
                BinaryOp::Sub => lhs
                    .checked_sub(rhs)
                    .ok_or_else(|| overflow_error(module, span, op)),
                BinaryOp::Mul => lhs
                    .checked_mul(rhs)
                    .ok_or_else(|| overflow_error(module, span, op)),
                BinaryOp::Div => {
                    if rhs == 0 {
                        Err(divide_by_zero_error(module, span, op))
                    } else {
                        lhs.checked_div(rhs)
                            .ok_or_else(|| overflow_error(module, span, op))
                    }
                }
                BinaryOp::Rem => {
                    if rhs == 0 {
                        Err(divide_by_zero_error(module, span, op))
                    } else {
                        lhs.checked_rem(rhs)
                            .ok_or_else(|| overflow_error(module, span, op))
                    }
                }
                BinaryOp::AddWrap => Ok(lhs.wrapping_add(rhs)),
                BinaryOp::SubWrap => Ok(lhs.wrapping_sub(rhs)),
                BinaryOp::MulWrap => Ok(lhs.wrapping_mul(rhs)),
                BinaryOp::BitAnd => Ok(lhs & rhs),
                BinaryOp::BitOr => Ok(lhs | rhs),
                BinaryOp::BitXor => Ok(lhs ^ rhs),
                BinaryOp::BitShl => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    Ok(lhs.wrapping_shl(shift))
                }
                BinaryOp::BitShr => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    Ok(lhs.wrapping_shr(shift))
                }
                BinaryOp::BitRotL => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    Ok(lhs.rotate_left(shift))
                }
                BinaryOp::BitRotR => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    Ok(lhs.rotate_right(shift))
                }
            }
        }
    };
}

impl_int_bin!(eval_int_bin_i8, i8);
impl_int_bin!(eval_int_bin_i16, i16);
impl_int_bin!(eval_int_bin_i32, i32);
impl_int_bin!(eval_int_bin_i64, i64);
impl_int_bin!(eval_int_bin_u8, u8);
impl_int_bin!(eval_int_bin_u16, u16);
impl_int_bin!(eval_int_bin_u32, u32);
impl_int_bin!(eval_int_bin_u64, u64);
