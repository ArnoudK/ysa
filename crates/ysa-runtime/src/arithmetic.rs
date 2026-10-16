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
    if ysa_sema::integer::layout(ty).is_some() {
        let (RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) = (lhs, rhs) else {
            return Err(invalid_binary_operands(module, span, ty));
        };
        return ysa_sema::integer::binary(ty, op, lhs, rhs)
            .map(RuntimeValue::Int)
            .map_err(|error| integer_error(module, span, op, error));
    }
    match (ty, lhs, rhs) {
        (Type::Flags { repr, .. }, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
            let value = match op {
                BinaryOp::BitAnd => lhs & rhs,
                BinaryOp::BitOr => lhs | rhs,
                BinaryOp::BitXor => lhs ^ rhs,
                _ => return Err(invalid_binary_operands(module, span, ty)),
            };
            let mask = match repr.bit_width() {
                8 => 0xff,
                16 => 0xffff,
                32 => 0xffff_ffff,
                64 => -1,
                _ => return Err(invalid_binary_operands(module, span, ty)),
            };
            Ok(RuntimeValue::Int(value & mask))
        }
        (Type::F32, RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
            eval_float_bin_f32(module, span, op, f32::from_bits(lhs), f32::from_bits(rhs))
                .map(|value| RuntimeValue::F32(value.to_bits()))
        }
        (Type::F64, RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
            eval_float_bin(module, span, op, f64::from_bits(lhs), f64::from_bits(rhs))
                .map(|value| RuntimeValue::F64(value.to_bits()))
        }
        _ => Err(invalid_binary_operands(module, span, ty)),
    }
}

fn integer_error(
    module: &MirModule,
    span: Span,
    op: BinaryOp,
    error: ysa_sema::integer::IntegerError,
) -> RuntimeError {
    use ysa_sema::integer::IntegerError;
    match error {
        IntegerError::Overflow => overflow_error(module, span, op),
        IntegerError::DivideByZero => divide_by_zero_error(module, span, op),
        IntegerError::InvalidShift { count, width } => RuntimeError::message(
            format!("shift count `{count}` is outside the valid range `0..{width}`"),
            module.source_path.clone(),
            Some(span),
        ),
        IntegerError::InvalidOperation => RuntimeError::message(
            "invalid integer operation",
            module.source_path.clone(),
            Some(span),
        ),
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
