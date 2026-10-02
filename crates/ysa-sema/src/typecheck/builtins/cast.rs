//! Cast builtin evaluation.

use super::{
    AggregateKind, Arc, BuiltinKind, Diagnostic, Expr, ExprAnalysisCtx, ResolvedName, Span, Type,
    Value, allocator_precision_can_erase, types_compatible_with_value,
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
    (target_ty.clone(), None, None)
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
    if !is_integer_type(target) || !is_integer_type(actual) {
        return false;
    }
    if let Some(Value::Int(value)) = const_value {
        return int_value_fits_type(*value, target);
    }
    true
}

pub(crate) fn truncate_allowed(target: &Type, actual: &Type) -> bool {
    let Some(target_bits) = int_type_bits(target) else {
        return false;
    };
    let Some(actual_bits) = int_type_bits(actual) else {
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
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Pointer {
                pointee: actual_pointee,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        ) => {
            (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_precision_can_erase(*expected_allocator, *actual_allocator)
                && (types_compatible_with_value(expected_pointee, actual_pointee, None)
                    || matches!(expected_pointee.as_ref(), Type::U8)
                    || matches!(actual_pointee.as_ref(), Type::U8))
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: false,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Pointer {
                pointee: actual_element,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            }
            | Type::UnknownArray {
                element: actual_element,
                zero_terminated: false,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        )
        | (
            Type::Pointer {
                pointee: expected_element,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::UnknownArray {
                element: actual_element,
                zero_terminated: false,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        ) => {
            (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_precision_can_erase(*expected_allocator, *actual_allocator)
                && (types_compatible_with_value(expected_element, actual_element, None)
                    || matches!(expected_element.as_ref(), Type::U8)
                    || matches!(actual_element.as_ref(), Type::U8))
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_precision_can_erase(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        _ => false,
    }
}

pub(crate) fn is_integer_type(ty: &Type) -> bool {
    int_type_bits(ty).is_some()
}

pub(crate) fn int_type_bits(ty: &Type) -> Option<u32> {
    match ty {
        Type::I8 | Type::U8 => Some(8),
        Type::I16 | Type::U16 => Some(16),
        Type::I32 | Type::U32 => Some(32),
        Type::I64 | Type::U64 | Type::ISize | Type::USize | Type::ConstInt => Some(64),
        _ => None,
    }
}

pub(crate) fn int_value_fits_type(value: i64, ty: &Type) -> bool {
    match ty {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 | Type::ISize | Type::ConstInt => true,
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 | Type::USize => value >= 0,
        _ => false,
    }
}
