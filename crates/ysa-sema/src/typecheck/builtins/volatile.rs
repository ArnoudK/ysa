//! Volatile memory-access builtin evaluation.

use super::{
    Arc, BuiltinKind, Diagnostic, Expr, ResolvedName, Span, Type, Value,
    types_compatible_with_value,
};

pub(crate) fn evaluate_volatile_builtin(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match kind {
        BuiltinKind::VolatileLoad => evaluate_volatile_load(span, args, diagnostics),
        BuiltinKind::VolatileStore => evaluate_volatile_store(span, args, diagnostics),
        _ => (Type::Unknown, None, None),
    }
}

fn evaluate_volatile_load(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 1 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@volatileLoad",
            "1 argument",
            Some(span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(pointee) = volatile_pointee(&args[0], false) else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@volatileLoad",
            "a pointer to a scalar value",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    (pointee, None, None)
}

fn evaluate_volatile_store(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@volatileStore",
            "2 arguments",
            Some(span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(pointee) = volatile_pointee(&args[0], true) else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@volatileStore",
            "a mutable pointer to a scalar value",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    if args[1].ty != Type::Unknown
        && !types_compatible_with_value(&pointee, &args[1].ty, args[1].const_value.as_ref())
    {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@volatileStore",
            format!("a value of type `{}`", pointee.display()),
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

fn volatile_pointee(expr: &Expr, require_mutable: bool) -> Option<Type> {
    match &expr.ty {
        Type::Pointer {
            pointee, mutable, ..
        } if (!require_mutable || *mutable) && pointee.supports_volatile_storage() => {
            Some(pointee.as_ref().clone())
        }
        _ => None,
    }
}
