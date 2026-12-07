use ysa_diagnostics::Span;
use ysa_mir::CastKind;
use ysa_sema::Type;

use crate::types::{RuntimeError, RuntimeValue};

use crate::eval::display_type;

pub(super) fn eval_cast(
    source_path: Option<&str>,
    span: Span,
    kind: CastKind,
    target_ty: &Type,
    value_ty: &Type,
    value: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    match kind {
        CastKind::Int => return eval_int_cast(source_path, span, target_ty, value_ty, &value),
        CastKind::Truncate => return eval_truncate(source_path, span, target_ty, value_ty, &value),
        CastKind::Ptr => {}
    }
    match (target_ty, value_ty, value) {
        (target, actual, value) if target == actual => Ok(value),
        (Type::UnknownArray { .. }, Type::Slice { .. }, RuntimeValue::Slice(slice)) => {
            Ok(RuntimeValue::Pointer(slice.pointer))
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
            source_path.map(str::to_owned),
            Some(span),
        )),
    }
}

fn eval_int_cast(
    source_path: Option<&str>,
    span: Span,
    target_ty: &Type,
    source_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            "@intCast requires an integer value",
            source_path.map(str::to_owned),
            Some(span),
        ));
    };
    ysa_sema::integer::cast(target_ty, source_ty, *value)
        .map(RuntimeValue::Int)
        .map_err(|_| {
            RuntimeError::message(
                "@intCast value out of range",
                source_path.map(str::to_owned),
                Some(span),
            )
        })
}

fn eval_truncate(
    source_path: Option<&str>,
    span: Span,
    target_ty: &Type,
    source_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            "@truncate requires an integer value",
            source_path.map(str::to_owned),
            Some(span),
        ));
    };
    ysa_sema::integer::truncate(target_ty, source_ty, *value)
        .map(RuntimeValue::Int)
        .map_err(|_| {
            RuntimeError::message(
                "invalid integer truncation",
                source_path.map(str::to_owned),
                Some(span),
            )
        })
}
