//! Miscellaneous builtins: links, layout, closures, this, imports.

use super::{
    AggregateType, Arc, BuiltinKind, CanonicalPath, ContainerId, DeclHead, Diagnostic, Expr,
    ExprAnalysisCtx, ExprKind, ResolvedKind, ResolvedName, Span, Type, Value,
    resolve_import_target, types_compatible_with_value,
};

pub(crate) fn evaluate_assert_builtin(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !(1..=2).contains(&args.len()) {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@assert",
            "a boolean condition and an optional compile-time string message",
            Some(span),
        ));
        return (Type::Unknown, None, None);
    }
    if !matches!(args[0].ty, Type::Bool | Type::Unknown) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@assert",
            "a boolean condition",
            Some(args[0].span),
        ));
    }
    if let Some(message) = args.get(1)
        && !matches!(message.const_value, Some(Value::String(_)))
    {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@assert",
            "a compile-time string message",
            Some(message.span),
        ));
    }
    (Type::Unit, None, None)
}

pub(crate) fn evaluate_splat_builtin(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let [array, value] = args else {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@splat",
            "a fixed-array type and an element value",
            Some(span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(Value::Type(ty @ Type::FixedArray { element, .. })) = &array.const_value else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@splat",
            "a fixed-array type as its first argument",
            Some(array.span),
        ));
        return (Type::Unknown, None, None);
    };
    if !types_compatible_with_value(element, &value.ty, value.const_value.as_ref()) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@splat",
            format!(
                "an element of type `{}`, got `{}`",
                element.display(),
                value.ty.display()
            ),
            Some(value.span),
        ));
    }
    (ty.clone(), None, None)
}

/// Reports a builtin called in an expression although it belongs elsewhere:
/// a top-level directive, an `@asm` statement, or a type position.
pub(crate) fn reject_builtin_in_expression(
    kind: &BuiltinKind,
    callee_span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let message = match kind {
        BuiltinKind::GlobalAsm | BuiltinKind::Export | BuiltinKind::Link => {
            "is only valid as a top-level directive"
        }
        BuiltinKind::Asm => "is only valid as a statement",
        _ => "is only valid where a type is expected",
    };
    diagnostics.push(Diagnostic::invalid_builtin_use(
        kind.name(),
        message,
        Some(callee_span),
    ));
    (Type::Unknown, None, None)
}

pub(crate) fn evaluate_link_set_builtin(
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    for arg in args {
        if !matches!(arg.ty, Type::Link | Type::LinkSet | Type::Unknown) {
            diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                "@linkSet",
                format!("`Link` or `LinkSet` arguments, got `{}`", arg.ty.display()),
                Some(arg.span),
            ));
            return (Type::Unknown, None, None);
        }
    }
    (Type::LinkSet, None, None)
}

pub(crate) fn evaluate_layout_builtin(
    kind: &BuiltinKind,
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let builtin = kind.name();
    if args.len() != 1 {
        let display = format!("@{builtin}");
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            display,
            "exactly one type argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(ty)) = args[0].const_value.as_ref() else {
        let display = format!("@{builtin}");
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            display,
            "a type as its only argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let layout = crate::layout_of_type(ty, ctx.struct_table, crate::default_target_layout());
    let Some(layout) = layout else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            builtin,
            format!(
                "`{}` has no runtime layout and cannot be measured",
                ty.display()
            ),
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    if *kind == BuiltinKind::TypeTrace {
        return (
            Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
            },
            None,
            None,
        );
    }
    let value = if *kind == BuiltinKind::SizeOf {
        layout.size
    } else {
        layout.align
    };
    let Ok(value) = i64::try_from(value) else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            builtin,
            "layout exceeds the supported integer range",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    (Type::USize, Some(Value::Int(value)), None)
}

/// Evaluates `@tagRepr(T)` into the integer type a represented tag is stored as.
pub(crate) fn evaluate_tag_repr_builtin(
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let [arg] = args else {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@tagRepr",
            "exactly one type argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(Value::Type(ty)) = arg.const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@tagRepr",
            "a type as its only argument",
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    };
    let kind = match ty {
        Type::Aggregate(aggregate) => ctx
            .struct_table
            .get_aggregate(aggregate)
            .map(|info| info.kind),
        _ => None,
    };
    match crate::model::decl::tag_repr_type(ty, kind) {
        Ok(repr) => (Type::Type, Some(Value::Type(repr)), None),
        Err(message) => {
            diagnostics.push(Diagnostic::invalid_builtin_use(
                "tagRepr",
                message,
                Some(arg.span),
            ));
            (Type::Unknown, None, None)
        }
    }
}

/// Evaluates `@offsetOf(T, "field")` into a `usize` compile-time constant.
pub(crate) fn evaluate_offset_of_builtin(
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@offsetOf",
            "a type and a field-name argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(ty)) = args[0].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@offsetOf",
            "a type as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(Value::String(field)) = args[1].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@offsetOf",
            "a string field name as its second argument",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Type::Aggregate(aggregate) = ty else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            "offsetOf",
            format!("`{}` is not an aggregate with named fields", ty.display()),
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    // Struct layouts are declaration-ordered with C alignment rules; unions
    // overlap every member at offset zero.
    let Some(info) = ctx.struct_table.get_aggregate(aggregate) else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            "offsetOf",
            format!("`{}` has no runtime layout", ty.display()),
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(field_layout) = info.layout.fields.iter().find(|entry| entry.name == *field) else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            "offsetOf",
            format!("`{}` has no field named `{field}`", ty.display()),
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Ok(offset) = i64::try_from(field_layout.offset) else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            "offsetOf",
            "field offset exceeds the supported integer range",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    (Type::USize, Some(Value::Int(offset)), None)
}

pub(crate) fn evaluate_closure_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@closure",
            "an environment-taking procedure and its environment pointer",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Type::Proc {
        params,
        return_type,
    } = &args[0].ty
    else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a procedure as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(environment_param) = params.first() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a procedure whose first parameter is the explicit environment pointer",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Type::Pointer { .. } = &args[1].ty else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "an environment pointer as its second argument",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    };
    if matches!(args[1].kind, ExprKind::AddressOf(_)) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "an explicitly allocated non-stack environment pointer",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    }
    if !types_compatible_with_value(&environment_param.ty, &args[1].ty, None) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            format!(
                "an environment pointer compatible with `{}`",
                environment_param.ty.display()
            ),
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    }
    if !matches!(args[0].const_value, Some(Value::ProcRef { .. })) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a named procedure as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    (
        Type::Proc {
            params: params[1..].to_vec().into(),
            return_type: Arc::clone(return_type),
        },
        None,
        None,
    )
}

pub(crate) fn evaluate_this_builtin(
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !args.is_empty() {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@This",
            "no arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let this_ty = ctx.heads.iter().find_map(|head| match head {
        DeclHead::Struct(item) if item.container_id == ctx.current_container_id => {
            Some(Type::Aggregate(AggregateType {
                decl_id: item.decl_id,
                module_key: Some(item.canonical_path.module.clone()),
                generated_identity: item.generated_identity.clone(),
                name: item.name.clone().into(),
            }))
        }
        _ => None,
    });
    match this_ty {
        Some(ty) => (Type::Type, Some(Value::Type(ty)), None),
        None if ctx.current_container_id == ContainerId(0) => (
            Type::Type,
            Some(Value::Type(Type::Module(CanonicalPath::new(
                ctx.local_module.clone(),
            )))),
            None,
        ),
        None => {
            diagnostics.push(Diagnostic::this_requires_type_container(Some(callee_span)));
            (Type::Unknown, None, None)
        }
    }
}

pub(crate) fn evaluate_import_builtin(
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(arg) = args.first() else {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@import",
            "one string argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    let ExprKind::String(target) = &arg.kind else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@import",
            "a string literal",
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(module_key) = resolve_import_target(
        ctx.module_registry.roots(),
        ctx.local_module,
        target,
        arg.span,
        diagnostics,
    ) else {
        return (Type::Unknown, None, None);
    };
    let module_id = if module_key == *ctx.local_module {
        ctx.local_module_id
    } else if let Some(module) = ctx.module_registry.get_by_module_key(&module_key) {
        module.module_id
    } else {
        diagnostics.push(Diagnostic::unknown_module(
            CanonicalPath::new(module_key).mangle(),
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    };
    let canonical_path = CanonicalPath::new(module_key);
    (
        Type::Module(canonical_path.clone()),
        Some(Value::Type(Type::Module(canonical_path.clone()))),
        Some(Arc::new(ResolvedName {
            name: target.clone(),
            decl_id: None,
            definition_module: canonical_path.module.clone(),
            definition_module_id: module_id,
            definition_span: arg.span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(canonical_path),
        })),
    )
}
