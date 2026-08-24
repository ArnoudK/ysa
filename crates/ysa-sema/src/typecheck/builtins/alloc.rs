//! Allocator and memory-copy builtin evaluation.

use super::{
    AllocatorKind, Arc, BuiltinKind, Diagnostic, Expr, ExprKind, ResolvedName, Span, Type, Value,
    allocator_kind_from_value, builtin_allocator_argument, gc_allocatable_type,
    gc_length_argument_valid, types_compatible_with_value,
};
pub(crate) fn evaluate_mem_set_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@memSet",
            "2 arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let dst = &args[0];
    let value = &args[1];
    let Type::Slice {
        element,
        mutable: true,
        ..
    } = &dst.ty
    else {
        let diagnostic = if matches!(dst.ty, Type::Slice { .. }) {
            Diagnostic::mem_set_destination_requires_mutable(Some(dst.span))
        } else {
            Diagnostic::mem_set_destination_requires_mutable_slice(dst.ty.display(), Some(dst.span))
        };
        diagnostics.push(diagnostic);
        return (Type::Unknown, None, None);
    };
    if value.ty != Type::Unknown
        && !types_compatible_with_value(element, &value.ty, value.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::mem_set_value_type_mismatch(
            element.display(),
            value.ty.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

pub(crate) fn evaluate_allocator_free(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(allocator_value) =
        builtin_allocator_argument("allocator.free", callee_span, args, 2, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    let allocator = allocator_kind_from_value(allocator_value);
    if matches!(allocator, Some(kind) if !matches!(kind, AllocatorKind::C)) {
        diagnostics.push(Diagnostic::allocator_free_unsupported(
            AllocatorKind::C.display(),
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    let value = &args[1];
    if let (Some(value_allocator), Some(allocator)) = (value.ty.allocator_kind(), allocator)
        && value_allocator != allocator
    {
        diagnostics.push(Diagnostic::allocator_value_mismatch(
            "allocator.free",
            allocator.display(),
            value_allocator.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    if !matches!(value.ty, Type::Pointer { .. } | Type::Slice { .. }) {
        diagnostics.push(Diagnostic::allocator_free_requires_pointer_or_slice(Some(
            value.span,
        )));
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

pub(crate) fn evaluate_mem_copy_builtin(
    kind: &BuiltinKind,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = kind.name();
    let expected_args = if matches!(kind, BuiltinKind::MemCopyN) {
        3
    } else {
        2
    };
    if args.len() != expected_args {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            format!("@{name}"),
            format!("{expected_args} arguments"),
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let dst = &args[0];
    let src = &args[1];
    let Type::Slice {
        element: dst_element,
        mutable: true,
        zero_terminated: dst_zero_terminated,
        gc_managed: dst_gc_managed,
        allocator: dst_allocator,
    } = &dst.ty
    else {
        let diagnostic = if matches!(dst.ty, Type::Slice { .. }) {
            Diagnostic::mem_copy_destination_requires_mutable(Some(dst.span))
        } else {
            Diagnostic::mem_copy_destination_requires_mutable_slice(
                dst.ty.display(),
                Some(dst.span),
            )
        };
        diagnostics.push(diagnostic);
        return (Type::Unknown, None, None);
    };
    let Type::Slice {
        element: src_element,
        zero_terminated: src_zero_terminated,
        gc_managed: src_gc_managed,
        allocator: src_allocator,
        ..
    } = &src.ty
    else {
        diagnostics.push(Diagnostic::mem_copy_source_requires_slice(
            src.ty.display(),
            Some(src.span),
        ));
        return (Type::Unknown, None, None);
    };
    if dst_zero_terminated != src_zero_terminated
        || dst_gc_managed != src_gc_managed
        || dst_allocator != src_allocator
        || dst_element.as_ref() != src_element.as_ref()
    {
        diagnostics.push(Diagnostic::mem_copy_slice_storage_mismatch(
            format!("@{name}"),
            dst.ty.display(),
            src.ty.display(),
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    if let Some(count) = args.get(2)
        && !validate_nonnegative_length("@memCopyN", "count", count, diagnostics)
    {
        return (Type::Unknown, None, None);
    }
    if let Some(diagnostic) = mem_copy_overlap_diagnostic(name, dst, src, args.get(2), callee_span)
    {
        diagnostics.push(diagnostic);
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

pub(crate) fn evaluate_allocator_realloc(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(allocator_value) =
        builtin_allocator_argument("allocator.realloc", callee_span, args, 3, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    let allocator = allocator_kind_from_value(allocator_value);
    if let Some(allocator @ (AllocatorKind::Arena | AllocatorKind::Stack)) = allocator {
        diagnostics.push(Diagnostic::allocator_unsupported_operation(
            "allocator.realloc",
            allocator.display(),
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    let value = &args[1];
    let Type::Slice {
        element,
        zero_terminated,
        mutable,
        gc_managed,
        allocator: value_allocator,
    } = &value.ty
    else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "allocator.realloc",
            "a slice value",
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    };
    if let (Some(value_allocator), Some(allocator)) = (value_allocator, allocator)
        && *value_allocator != allocator
    {
        diagnostics.push(Diagnostic::allocator_value_mismatch(
            "allocator.realloc",
            allocator.display(),
            value_allocator.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    if !validate_nonnegative_length("allocator.realloc", "length", &args[2], diagnostics) {
        return (Type::Unknown, None, None);
    }
    (
        Type::Slice {
            element: Arc::clone(element),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator,
        },
        None,
        None,
    )
}

pub(crate) fn evaluate_allocator_create(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some((allocator_value, element_ty)) =
        allocator_element_type("allocator.create", callee_span, args, 2, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    (
        Type::Pointer {
            pointee: Arc::new(element_ty.clone()),
            mutable: true,
            gc_managed: matches!(
                allocator_value.const_value,
                Some(Value::Allocator(AllocatorKind::Gc))
            ),
            allocator: allocator_kind_from_value(allocator_value),
        },
        None,
        None,
    )
}

pub(crate) fn evaluate_allocator_alloc(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some((allocator_value, element_ty)) =
        allocator_element_type("allocator.alloc", callee_span, args, 3, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    if !validate_nonnegative_length("allocator.alloc", "length", &args[2], diagnostics) {
        return (Type::Unknown, None, None);
    }
    (
        Type::Slice {
            element: Arc::new(element_ty.clone()),
            zero_terminated: false,
            mutable: true,
            gc_managed: matches!(
                allocator_value.const_value,
                Some(Value::Allocator(AllocatorKind::Gc))
            ),
            allocator: allocator_kind_from_value(allocator_value),
        },
        None,
        None,
    )
}

pub(crate) fn allocator_element_type<'a>(
    name: &str,
    callee_span: Span,
    args: &'a [Expr],
    expected_args: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(&'a Expr, &'a Type)> {
    let allocator =
        builtin_allocator_argument(name, callee_span, args, expected_args, diagnostics)?;
    let type_arg = &args[1];
    let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            name,
            "a type as its first argument",
            Some(type_arg.span),
        ));
        return None;
    };
    if !gc_allocatable_type(element_ty) {
        diagnostics.push(Diagnostic::allocator_cannot_allocate_comptime_only(
            name,
            element_ty.display(),
            Some(type_arg.span),
        ));
        return None;
    }
    Some((allocator, element_ty))
}

pub(crate) fn validate_nonnegative_length(
    builtin: &str,
    argument: &str,
    value: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if !gc_length_argument_valid(value) {
        diagnostics.push(Diagnostic::builtin_integer_argument_type_mismatch(
            builtin,
            argument,
            value.ty.display(),
            Some(value.span),
        ));
        return false;
    }
    if matches!(value.const_value, Some(Value::Int(value)) if value < 0) {
        diagnostics.push(Diagnostic::builtin_integer_argument_negative(
            builtin,
            argument,
            Some(value.span),
        ));
        return false;
    }
    true
}

pub(crate) fn allocator_precision_can_erase(
    target: Option<AllocatorKind>,
    actual: Option<AllocatorKind>,
) -> bool {
    target == actual || target.is_none() && actual.is_some()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SliceAliasView {
    root: String,
    start: Option<i64>,
    end: Option<i64>,
}

pub(crate) fn mem_copy_overlap_diagnostic(
    name: &str,
    dst: &Expr,
    src: &Expr,
    count: Option<&Expr>,
    callee_span: Span,
) -> Option<Diagnostic> {
    let mut dst_view = slice_alias_view(dst)?;
    let mut src_view = slice_alias_view(src)?;
    if dst_view.root != src_view.root {
        return None;
    }

    if let Some(count) = count.and_then(const_int_value) {
        if count == 0 {
            return None;
        }
        dst_view = view_window_with_count(dst_view, count);
        src_view = view_window_with_count(src_view, count);
    }

    let overlaps = if dst_view == src_view {
        true
    } else {
        known_ranges_overlap(&dst_view, &src_view).unwrap_or(false)
    };
    if !overlaps {
        return None;
    }

    Some(Diagnostic::mem_copy_overlap(
        format!("@{name}"),
        Some(if src.span == Span::new(0, 0) {
            callee_span
        } else {
            src.span
        }),
    ))
}

pub(crate) fn slice_alias_view(expr: &Expr) -> Option<SliceAliasView> {
    match &expr.kind {
        ExprKind::Name(name) => Some(SliceAliasView {
            root: name.clone(),
            start: Some(0),
            end: None,
        }),
        ExprKind::Field(base, field) => {
            let base = slice_alias_view(base)?;
            if base.start != Some(0) || base.end.is_some() {
                return None;
            }
            Some(SliceAliasView {
                root: format!("{}.{}", base.root, field),
                start: Some(0),
                end: None,
            })
        }
        ExprKind::SliceRange { base, start, end } => {
            let base = slice_alias_view(base)?;
            let base_start = base.start?;
            let start = const_int_value(start)?;
            let start = base_start.checked_add(start)?;
            let end = match end {
                Some(end) => Some(base_start.checked_add(const_int_value(end)?)?),
                None => base.end,
            };
            Some(SliceAliasView {
                root: base.root,
                start: Some(start),
                end,
            })
        }
        _ => None,
    }
}

pub(crate) fn const_int_value(expr: &Expr) -> Option<i64> {
    match expr.const_value {
        Some(Value::Int(value)) => Some(value),
        _ => None,
    }
}

pub(crate) fn view_window_with_count(mut view: SliceAliasView, count: i64) -> SliceAliasView {
    if let Some(start) = view.start {
        view.end = start.checked_add(count);
    }
    view
}

pub(crate) fn known_ranges_overlap(left: &SliceAliasView, right: &SliceAliasView) -> Option<bool> {
    let left_start = left.start?;
    let left_end = left.end?;
    let right_start = right.start?;
    let right_end = right.end?;
    Some(left_start < right_end && right_start < left_end)
}
