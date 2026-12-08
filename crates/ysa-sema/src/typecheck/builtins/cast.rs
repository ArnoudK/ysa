//! Cast builtin evaluation.

use super::{
    AggregateKind, Arc, BuiltinKind, Diagnostic, Expr, ExprAnalysisCtx, ResolvedName, Span, Type,
    Value, types_compatible_with_value,
};
pub(crate) fn evaluate_cast_builtin(
    kind: &BuiltinKind,
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = kind.name();
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            format!("@{name}"),
            "2 arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(target_ty)) = args[0].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            format!("@{name}"),
            "a type as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let value = &args[1];
    if matches!(kind, BuiltinKind::PtrCast)
        && let Some(name) = opaque_cast_outside_owner(target_ty, &value.ty, ctx)
    {
        diagnostics.push(Diagnostic::opaque_operation(
            name,
            "pointer casts outside its defining module",
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    let valid = match kind {
        BuiltinKind::IntCast => int_cast_allowed(target_ty, &value.ty, value.const_value.as_ref()),
        BuiltinKind::Truncate => truncate_allowed(target_ty, &value.ty),
        BuiltinKind::PtrCast => ptr_cast_allowed(target_ty, &value.ty),
        BuiltinKind::FloatFromInt => {
            is_float(target_ty) && crate::integer::layout(&value.ty).is_some()
        }
        BuiltinKind::IntFromFloat => {
            int_from_float_allowed(target_ty, &value.ty, value.const_value.as_ref())
        }
        BuiltinKind::FloatCast => is_float(target_ty) && is_float_value(&value.ty),
        _ => {
            diagnostics.push(Diagnostic::compile_error(
                format!("compiler routed non-cast builtin `@{name}` to cast evaluation"),
                Some(callee_span),
            ));
            return (Type::Unknown, None, None);
        }
    };
    if !valid {
        diagnostics.push(Diagnostic::builtin_conversion_not_allowed(
            format!("@{name}"),
            value.ty.display(),
            target_ty.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    let const_value = match (kind, value.const_value.as_ref()) {
        (BuiltinKind::IntCast, Some(Value::Int(integer))) => {
            crate::integer::cast(target_ty, &value.ty, *integer)
                .ok()
                .map(Value::Int)
        }
        (BuiltinKind::Truncate, Some(Value::Int(integer))) => {
            crate::integer::truncate(target_ty, &value.ty, *integer)
                .ok()
                .map(Value::Int)
        }
        (BuiltinKind::FloatFromInt, Some(Value::Int(integer))) => {
            crate::float::from_int(target_ty, &value.ty, *integer)
                .ok()
                .map(|float| Value::Float(float.to_bits()))
        }
        (BuiltinKind::IntFromFloat, Some(Value::Float(bits))) => {
            crate::float::round_to(&value.ty, f64::from_bits(*bits))
                .and_then(|float| crate::float::to_int(target_ty, float))
                .ok()
                .map(Value::Int)
        }
        (BuiltinKind::FloatCast, Some(Value::Float(bits))) => {
            crate::float::round_to(&value.ty, f64::from_bits(*bits))
                .and_then(|float| crate::float::round_to(target_ty, float))
                .ok()
                .map(|float| Value::Float(float.to_bits()))
        }
        _ => None,
    };
    (target_ty.clone(), const_value, None)
}

pub(crate) fn opaque_cast_outside_owner(
    target: &Type,
    actual: &Type,
    ctx: &ExprAnalysisCtx<'_>,
) -> Option<String> {
    [target, actual]
        .into_iter()
        .filter_map(|ty| match ty {
            Type::Pointer { pointee, .. }
            | Type::UnknownArray {
                element: pointee, ..
            } => match pointee.as_ref() {
                Type::Aggregate(aggregate) => Some(aggregate),
                _ => None,
            },
            _ => None,
        })
        .find_map(|aggregate| {
            let info = ctx.struct_table.get_aggregate(aggregate)?;
            (matches!(info.kind, AggregateKind::Opaque)
                && aggregate.module_key.as_ref() != Some(ctx.local_module))
            .then(|| aggregate.name.to_string())
        })
}

pub(crate) fn int_cast_allowed(target: &Type, actual: &Type, const_value: Option<&Value>) -> bool {
    if crate::integer::layout(target).is_none() || crate::integer::layout(actual).is_none() {
        return false;
    }
    if let Some(Value::Int(value)) = const_value {
        return crate::integer::cast(target, actual, *value).is_ok();
    }
    true
}

fn is_float(ty: &Type) -> bool {
    matches!(ty, Type::F32 | Type::F64)
}

fn is_float_value(ty: &Type) -> bool {
    matches!(ty, Type::F32 | Type::F64 | Type::ConstFloat)
}

/// A constant source must convert without leaving the target range, so the
/// error appears at compile time instead of as a trap.
fn int_from_float_allowed(target: &Type, actual: &Type, const_value: Option<&Value>) -> bool {
    if crate::integer::layout(target).is_none() || !is_float_value(actual) {
        return false;
    }
    if let Some(Value::Float(bits)) = const_value {
        return crate::float::round_to(actual, f64::from_bits(*bits))
            .and_then(|float| crate::float::to_int(target, float))
            .is_ok();
    }
    true
}

pub(crate) fn truncate_allowed(target: &Type, actual: &Type) -> bool {
    let Some((target_bits, _)) = crate::integer::layout(target) else {
        return false;
    };
    let Some((actual_bits, _)) = crate::integer::layout(actual) else {
        return false;
    };
    target_bits < actual_bits
}

pub(crate) fn ptr_cast_allowed(target: &Type, actual: &Type) -> bool {
    if target == actual {
        return true;
    }
    match (target, actual) {
        (
            Type::Pointer {
                pointee: expected_pointee,
                mutable: expected_mutable,
            },
            Type::Pointer {
                pointee: actual_pointee,
                mutable: actual_mutable,
            },
        ) => {
            (!*expected_mutable || *actual_mutable)
                && (types_compatible_with_value(expected_pointee, actual_pointee, None)
                    || matches!(expected_pointee.as_ref(), Type::U8)
                    || matches!(actual_pointee.as_ref(), Type::U8))
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: false,
                mutable: expected_mutable,
            },
            Type::Pointer {
                pointee: actual_element,
                mutable: actual_mutable,
            }
            | Type::UnknownArray {
                element: actual_element,
                zero_terminated: false,
                mutable: actual_mutable,
            },
        )
        | (
            Type::Pointer {
                pointee: expected_element,
                mutable: expected_mutable,
            },
            Type::UnknownArray {
                element: actual_element,
                zero_terminated: false,
                mutable: actual_mutable,
            },
        ) => {
            (!*expected_mutable || *actual_mutable)
                && (types_compatible_with_value(expected_element, actual_element, None)
                    || matches!(expected_element.as_ref(), Type::U8)
                    || matches!(actual_element.as_ref(), Type::U8))
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: expected_mutable,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: actual_mutable,
            },
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && (!*expected_mutable || *actual_mutable)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        _ => false,
    }
}
