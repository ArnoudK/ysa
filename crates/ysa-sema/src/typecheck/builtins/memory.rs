//! Memory-copy and fill builtin evaluation.

use super::{
    Arc, BuiltinKind, Diagnostic, Expr, ExprKind, ResolvedName, Span, Type, Value,
    integer_argument_valid, types_compatible_with_value,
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
        let (expected, actual) = Type::display_mismatch(element, &value.ty);
        diagnostics.push(Diagnostic::mem_set_value_type_mismatch(
            expected,
            actual,
            Some(value.span),
        ));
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
        ..
    } = &src.ty
    else {
        diagnostics.push(Diagnostic::mem_copy_source_requires_slice(
            src.ty.display(),
            Some(src.span),
        ));
        return (Type::Unknown, None, None);
    };
    if dst_zero_terminated != src_zero_terminated || dst_element.as_ref() != src_element.as_ref() {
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

pub(crate) fn validate_nonnegative_length(
    builtin: &str,
    argument: &str,
    value: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if !integer_argument_valid(value) {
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
