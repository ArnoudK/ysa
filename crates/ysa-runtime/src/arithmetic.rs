use ysa_diagnostics::Span;
use ysa_mir::MirModule;
use ysa_sema::{BinaryOp, Type};

use crate::{
    eval::display_type,
    types::{RuntimeError, RuntimeValue},
};

#[expect(
    clippy::too_many_lines,
    reason = "runtime arithmetic dispatch keeps located errors consistent"
)]
pub(crate) fn eval_binary(
    module: &MirModule,
    span: Span,
    ty: &Type,
    op: BinaryOp,
    lhs: RuntimeValue,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::I8 => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_i8(module, span, op, lhs, rhs)
                    .map(|value| RuntimeValue::Int(i64::from(value)))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::I16 => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_i16(module, span, op, lhs, rhs)
                    .map(|value| RuntimeValue::Int(i64::from(value)))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::I32 => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_i32(module, span, op, lhs, rhs)
                    .map(|value| RuntimeValue::Int(i64::from(value)))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::I64 | Type::ISize | Type::ConstInt => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_i64(module, span, op, lhs, rhs).map(RuntimeValue::Int)
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::U8 => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_u8(module, span, op, lhs, rhs)
                    .map(|value| RuntimeValue::Int(i64::from(value)))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::U16 => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_u16(module, span, op, lhs, rhs)
                    .map(|value| RuntimeValue::Int(i64::from(value)))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::U32 => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_u32(module, span, op, lhs, rhs)
                    .map(|value| RuntimeValue::Int(i64::from(value)))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::U64 | Type::USize => match (lhs, rhs) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
                eval_int_bin_u64(module, span, op, lhs, rhs)
                    .and_then(|value| {
                        i64::try_from(value).map_err(|_| overflow_error(module, span, op))
                    })
                    .map(RuntimeValue::Int)
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::Flags { repr, .. } => match (lhs, rhs, op) {
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs), BinaryOp::BitAnd) => {
                Ok(RuntimeValue::Int(lhs & rhs))
            }
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs), BinaryOp::BitOr) => {
                Ok(RuntimeValue::Int(lhs | rhs))
            }
            (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs), BinaryOp::BitXor) => {
                let value = lhs ^ rhs;
                let masked = match repr.bit_width() {
                    8 => value & 0xff,
                    16 => value & 0xffff,
                    32 => value & 0xffff_ffff,
                    64 => value,
                    _ => return Err(invalid_binary_operands(module, span, ty)),
                };
                Ok(RuntimeValue::Int(masked))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::F32 => match (lhs, rhs) {
            (RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
                eval_float_bin_f32(module, span, op, f32::from_bits(lhs), f32::from_bits(rhs))
                    .map(|value| RuntimeValue::F32(value.to_bits()))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
        Type::F64 => match (lhs, rhs) {
            (RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
                eval_float_bin_f64(module, span, op, f64::from_bits(lhs), f64::from_bits(rhs))
                    .map(|value| RuntimeValue::F64(value.to_bits()))
            }
            _ => Err(invalid_binary_operands(module, span, ty)),
        },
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

fn invalid_binary_operands(module: &MirModule, span: Span, ty: &Type) -> RuntimeError {
    RuntimeError::message(
        format!(
            "runtime binary operands do not match `{}`",
            display_type(ty)
        ),
        module.source_path.clone(),
        Some(span),
    )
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
        BinaryOp::FloatAdd => "+.",
        BinaryOp::FloatSub => "-.",
        BinaryOp::FloatMul => "*.",
        BinaryOp::FloatDiv => "/.",
        BinaryOp::FloatRem => "%.",
        BinaryOp::AddWrap => "+%",
        BinaryOp::SubWrap => "-%",
        BinaryOp::MulWrap => "*%",
        BinaryOp::AddSat => "+|",
        BinaryOp::SubSat => "-|",
        BinaryOp::MulSat => "*|",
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
                BinaryOp::FloatAdd
                | BinaryOp::FloatSub
                | BinaryOp::FloatMul
                | BinaryOp::FloatDiv
                | BinaryOp::FloatRem => Err(RuntimeError::message(
                    format!(
                        "runtime integer binary operation `{}` is not supported",
                        op_name(op)
                    ),
                    module.source_path.clone(),
                    Some(span),
                )),
                BinaryOp::AddWrap => Ok(lhs.wrapping_add(rhs)),
                BinaryOp::SubWrap => Ok(lhs.wrapping_sub(rhs)),
                BinaryOp::MulWrap => Ok(lhs.wrapping_mul(rhs)),
                BinaryOp::AddSat => Ok(lhs.saturating_add(rhs)),
                BinaryOp::SubSat => Ok(lhs.saturating_sub(rhs)),
                BinaryOp::MulSat => Ok(lhs.saturating_mul(rhs)),
                BinaryOp::BitAnd => Ok(lhs & rhs),
                BinaryOp::BitOr => Ok(lhs | rhs),
                BinaryOp::BitXor => Ok(lhs ^ rhs),
                BinaryOp::BitShl => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    if shift >= <$ty>::BITS {
                        return Err(RuntimeError::message(
                            format!(
                                "shift count `{shift}` is outside the valid range `0..{}`",
                                <$ty>::BITS
                            ),
                            module.source_path.clone(),
                            Some(span),
                        ));
                    }
                    Ok(lhs << shift)
                }
                BinaryOp::BitShr => {
                    let shift = u32::try_from(rhs).map_err(|_| overflow_error(module, span, op))?;
                    if shift >= <$ty>::BITS {
                        return Err(RuntimeError::message(
                            format!(
                                "shift count `{shift}` is outside the valid range `0..{}`",
                                <$ty>::BITS
                            ),
                            module.source_path.clone(),
                            Some(span),
                        ));
                    }
                    Ok(lhs >> shift)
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

fn eval_float_bin_f32(
    module: &MirModule,
    span: Span,
    op: BinaryOp,
    lhs: f32,
    rhs: f32,
) -> Result<f32, RuntimeError> {
    match op {
        BinaryOp::FloatAdd => Ok(lhs + rhs),
        BinaryOp::FloatSub => Ok(lhs - rhs),
        BinaryOp::FloatMul => Ok(lhs * rhs),
        BinaryOp::FloatDiv => Ok(lhs / rhs),
        BinaryOp::FloatRem => Ok(lhs % rhs),
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Rem
        | BinaryOp::AddWrap
        | BinaryOp::SubWrap
        | BinaryOp::MulWrap
        | BinaryOp::AddSat
        | BinaryOp::SubSat
        | BinaryOp::MulSat
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::BitShl
        | BinaryOp::BitShr
        | BinaryOp::BitRotL
        | BinaryOp::BitRotR => Err(RuntimeError::message(
            format!(
                "runtime float binary operation `{}` is not supported",
                op_name(op)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn eval_float_bin_f64(
    module: &MirModule,
    span: Span,
    op: BinaryOp,
    lhs: f64,
    rhs: f64,
) -> Result<f64, RuntimeError> {
    eval_float_bin(module, span, op, lhs, rhs)
}

fn eval_float_bin(
    module: &MirModule,
    span: Span,
    op: BinaryOp,
    lhs: f64,
    rhs: f64,
) -> Result<f64, RuntimeError> {
    match op {
        BinaryOp::FloatAdd => Ok(lhs + rhs),
        BinaryOp::FloatSub => Ok(lhs - rhs),
        BinaryOp::FloatMul => Ok(lhs * rhs),
        BinaryOp::FloatDiv => Ok(lhs / rhs),
        BinaryOp::FloatRem => Ok(lhs % rhs),
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Rem
        | BinaryOp::AddWrap
        | BinaryOp::SubWrap
        | BinaryOp::MulWrap
        | BinaryOp::AddSat
        | BinaryOp::SubSat
        | BinaryOp::MulSat
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::BitShl
        | BinaryOp::BitShr
        | BinaryOp::BitRotL
        | BinaryOp::BitRotR => Err(RuntimeError::message(
            format!(
                "runtime float binary operation `{}` is not supported",
                op_name(op)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

#[cfg(test)]
mod tests {
    use ysa_mir::{MirModule, MirStructTable};

    use super::*;
    use crate::RuntimeErrorKind;

    trait RequiredError<E> {
        fn required_error(self) -> E;
    }

    impl<T, E> RequiredError<E> for Result<T, E> {
        fn required_error(self) -> E {
            let Err(error) = self else {
                panic!("expected runtime arithmetic error");
            };
            error
        }
    }

    #[test]
    fn rejects_runtime_shift_counts_outside_the_integer_width() {
        let module = MirModule {
            source_path: Some("shift.ysa".to_string()),
            line_starts: vec![0],
            structs: MirStructTable::new(),
            functions: vec![],
            global_asm: Vec::new(),
        };
        let span = Span::new(3, 9);
        let error = eval_binary(
            &module,
            span,
            &Type::U8,
            BinaryOp::BitShl,
            RuntimeValue::Int(1),
            RuntimeValue::Int(8),
        )
        .required_error();

        assert!(matches!(
            error.kind,
            RuntimeErrorKind::Message(ref message)
                if message.contains("outside the valid range `0..8`")
        ));
        assert_eq!(error.source_path.as_deref(), Some("shift.ysa"));
        assert_eq!(error.span, Some(span));
    }
}
