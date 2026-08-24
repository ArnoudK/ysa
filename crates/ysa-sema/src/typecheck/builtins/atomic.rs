//! Atomic builtin evaluation.

use super::{
    Arc, BuiltinKind, Diagnostic, Expr, MemoryOrder, ResolvedName, Span, Type, Value,
    types_compatible_with_value,
};
pub(crate) fn evaluate_atomic_builtin(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match kind {
        BuiltinKind::AtomicInit => evaluate_atomic_init(span, args, diagnostics),
        BuiltinKind::AtomicLoad => evaluate_atomic_load(span, args, diagnostics),
        BuiltinKind::AtomicStore => evaluate_atomic_store(span, args, diagnostics),
        BuiltinKind::AtomicCompareExchange => {
            evaluate_atomic_compare_exchange(span, args, diagnostics)
        }
        BuiltinKind::AtomicExchange
        | BuiltinKind::AtomicFetchAdd
        | BuiltinKind::AtomicFetchSub
        | BuiltinKind::AtomicFetchAnd
        | BuiltinKind::AtomicFetchOr
        | BuiltinKind::AtomicFetchXor => evaluate_atomic_update(kind, span, args, diagnostics),
        _ => (Type::Unknown, None, None),
    }
}

pub(crate) fn evaluate_atomic_init(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !expect_atomic_arg_count("@atomicInit", span, args, 2, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(inner)) = args[0].const_value.as_ref() else {
        atomic_expectation(
            "@atomicInit",
            "a type as its first argument",
            &args[0],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    };
    if !atomic_value_type_supported(inner) {
        atomic_expectation(
            "@atomicInit",
            "an integer, boolean, or non-GC pointer type",
            &args[0],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    if !types_compatible_with_value(inner, &args[1].ty, args[1].const_value.as_ref()) {
        atomic_expectation(
            "@atomicInit",
            format!("an initial value of type `{}`", inner.display()),
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (Type::Atomic(Arc::new(inner.clone())), None, None)
}

pub(crate) fn evaluate_atomic_load(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !expect_atomic_arg_count("@atomicLoad", span, args, 2, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], false, "@atomicLoad", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    let Some(order) = atomic_order(&args[1], "@atomicLoad", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if matches!(order, MemoryOrder::Release | MemoryOrder::AcqRel) {
        atomic_expectation(
            "@atomicLoad",
            "`.relaxed`, `.acquire`, or `.seq_cst` ordering",
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (inner, None, None)
}

pub(crate) fn evaluate_atomic_store(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !expect_atomic_arg_count("@atomicStore", span, args, 3, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], true, "@atomicStore", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if !types_compatible_with_value(&inner, &args[1].ty, args[1].const_value.as_ref()) {
        atomic_expectation(
            "@atomicStore",
            format!("a value of type `{}`", inner.display()),
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    let Some(order) = atomic_order(&args[2], "@atomicStore", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if matches!(order, MemoryOrder::Acquire | MemoryOrder::AcqRel) {
        atomic_expectation(
            "@atomicStore",
            "`.relaxed`, `.release`, or `.seq_cst` ordering",
            &args[2],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

pub(crate) fn evaluate_atomic_update(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = format!("@{}", kind.name());
    if !expect_atomic_arg_count(&name, span, args, 3, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], true, &name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if !atomic_update_type_supported(kind, &inner) {
        atomic_expectation(
            &name,
            "an atomic value type supported by this operation",
            &args[0],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    if !types_compatible_with_value(&inner, &args[1].ty, args[1].const_value.as_ref()) {
        atomic_expectation(
            &name,
            format!("a value of type `{}`", inner.display()),
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    if atomic_order(&args[2], &name, diagnostics).is_none() {
        return (Type::Unknown, None, None);
    }
    (inner, None, None)
}

pub(crate) fn atomic_update_type_supported(kind: &BuiltinKind, ty: &Type) -> bool {
    match kind {
        BuiltinKind::AtomicExchange => atomic_value_type_supported(ty),
        BuiltinKind::AtomicFetchAdd | BuiltinKind::AtomicFetchSub => is_atomic_integer(ty),
        BuiltinKind::AtomicFetchAnd | BuiltinKind::AtomicFetchOr | BuiltinKind::AtomicFetchXor => {
            is_atomic_integer(ty) || matches!(ty, Type::Bool)
        }
        _ => false,
    }
}

pub(crate) fn evaluate_atomic_compare_exchange(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = "@atomicCompareExchange";
    if !expect_atomic_arg_count(name, span, args, 5, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], true, name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    for value in &args[1..=2] {
        if !types_compatible_with_value(&inner, &value.ty, value.const_value.as_ref()) {
            atomic_expectation(
                name,
                format!("expected and desired values of type `{}`", inner.display()),
                value,
                diagnostics,
            );
            return (Type::Unknown, None, None);
        }
    }
    let Some(success) = atomic_order(&args[3], name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    let Some(failure) = atomic_order(&args[4], name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if !valid_failure_order(success, failure) {
        atomic_expectation(
            name,
            "a failure ordering no stronger than success and without release semantics",
            &args[4],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (inner, None, None)
}

pub(crate) fn expect_atomic_arg_count(
    name: &str,
    span: Span,
    args: &[Expr],
    expected: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if args.len() == expected {
        return true;
    }
    diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
        name,
        format!("{expected} arguments"),
        Some(span),
    ));
    false
}

pub(crate) fn atomic_pointee(
    expr: &Expr,
    require_mutable: bool,
    name: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Type> {
    match &expr.ty {
        Type::Pointer {
            pointee, mutable, ..
        } if !require_mutable || *mutable => {
            if let Type::Atomic(inner) = pointee.as_ref() {
                Some(inner.as_ref().clone())
            } else {
                atomic_expectation(name, "a pointer to an atomic value", expr, diagnostics);
                None
            }
        }
        _ => {
            atomic_expectation(
                name,
                if require_mutable {
                    "a mutable pointer to an atomic value"
                } else {
                    "a pointer to an atomic value"
                },
                expr,
                diagnostics,
            );
            None
        }
    }
}

pub(crate) fn atomic_order(
    expr: &Expr,
    name: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<MemoryOrder> {
    let Some(Value::MemoryOrder(order)) = expr.const_value.as_ref() else {
        atomic_expectation(
            name,
            "an explicit atomic memory ordering",
            expr,
            diagnostics,
        );
        return None;
    };
    Some(*order)
}

pub(crate) fn atomic_expectation(
    name: &str,
    expectation: impl Into<String>,
    expr: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
) {
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        name,
        expectation,
        Some(expr.span),
    ));
}

pub(crate) fn atomic_value_type_supported(ty: &Type) -> bool {
    ty.supports_atomic_storage()
}

pub(crate) fn is_atomic_integer(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::U8 | Type::U16 | Type::U32 | Type::U64
    )
}

pub(crate) fn valid_failure_order(success: MemoryOrder, failure: MemoryOrder) -> bool {
    match failure {
        MemoryOrder::Release | MemoryOrder::AcqRel => false,
        MemoryOrder::Relaxed => true,
        MemoryOrder::Acquire => matches!(
            success,
            MemoryOrder::Acquire | MemoryOrder::AcqRel | MemoryOrder::SeqCst
        ),
        MemoryOrder::SeqCst => matches!(success, MemoryOrder::SeqCst),
    }
}

pub(crate) fn memory_order_for_member(name: &str) -> Option<MemoryOrder> {
    match name {
        "relaxed" => Some(MemoryOrder::Relaxed),
        "acquire" => Some(MemoryOrder::Acquire),
        "release" => Some(MemoryOrder::Release),
        "acq_rel" => Some(MemoryOrder::AcqRel),
        "seq_cst" => Some(MemoryOrder::SeqCst),
        _ => None,
    }
}
