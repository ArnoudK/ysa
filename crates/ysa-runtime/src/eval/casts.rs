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
        CastKind::FloatFromInt => {
            return eval_float_from_int(source_path, span, target_ty, value_ty, &value);
        }
        CastKind::IntFromFloat => return eval_int_from_float(source_path, span, target_ty, &value),
        CastKind::Float => return eval_float_cast(source_path, span, target_ty, &value),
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

fn eval_float_from_int(
    source_path: Option<&str>,
    span: Span,
    target_ty: &Type,
    source_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            "@floatFromInt requires an integer value",
            source_path.map(str::to_owned),
            Some(span),
        ));
    };
    let float = ysa_sema::float::from_int(target_ty, source_ty, *value).map_err(|_| {
        RuntimeError::message(
            "invalid @floatFromInt conversion",
            source_path.map(str::to_owned),
            Some(span),
        )
    })?;
    float_value(source_path, span, target_ty, float)
}

fn eval_int_from_float(
    source_path: Option<&str>,
    span: Span,
    target_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let float = float_operand(source_path, span, "@intFromFloat", value)?;
    ysa_sema::float::to_int(target_ty, float)
        .map(RuntimeValue::Int)
        .map_err(|_| {
            RuntimeError::message(
                "@intFromFloat value out of range",
                source_path.map(str::to_owned),
                Some(span),
            )
        })
}

fn eval_float_cast(
    source_path: Option<&str>,
    span: Span,
    target_ty: &Type,
    value: &RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let float = float_operand(source_path, span, "@floatCast", value)?;
    let rounded = ysa_sema::float::round_to(target_ty, float).map_err(|_| {
        RuntimeError::message(
            "invalid @floatCast conversion",
            source_path.map(str::to_owned),
            Some(span),
        )
    })?;
    float_value(source_path, span, target_ty, rounded)
}

fn float_operand(
    source_path: Option<&str>,
    span: Span,
    builtin: &str,
    value: &RuntimeValue,
) -> Result<f64, RuntimeError> {
    match value {
        RuntimeValue::F32(bits) => Ok(f64::from(f32::from_bits(*bits))),
        RuntimeValue::F64(bits) => Ok(f64::from_bits(*bits)),
        _ => Err(RuntimeError::message(
            format!("{builtin} requires a float value"),
            source_path.map(str::to_owned),
            Some(span),
        )),
    }
}

/// Stores a float that already holds a value of `target_ty` exactly.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value was rounded to f32 before it reaches this narrowing"
)]
fn float_value(
    source_path: Option<&str>,
    span: Span,
    target_ty: &Type,
    value: f64,
) -> Result<RuntimeValue, RuntimeError> {
    match target_ty {
        Type::F32 => Ok(RuntimeValue::F32((value as f32).to_bits())),
        Type::F64 => Ok(RuntimeValue::F64(value.to_bits())),
        _ => Err(RuntimeError::message(
            format!(
                "float conversion target `{}` is not a float type",
                display_type(target_ty)
            ),
            source_path.map(str::to_owned),
            Some(span),
        )),
    }
}
