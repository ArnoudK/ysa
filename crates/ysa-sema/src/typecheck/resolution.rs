use super::types::{
    error_union_message, nullable_to_nonnullable_message, types_compatible_with_value,
};
use super::*;

pub(crate) fn current_module_key(heads: &[&DeclHead]) -> ModuleKey {
    heads
        .first()
        .map(|head| head.canonical_module_key())
        .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string()))
}

pub(crate) fn can_resolve_container_member(base: &Expr) -> bool {
    matches!(base.ty, Type::Module(_))
        || matches!(
            base.const_value.as_ref(),
            Some(Value::Type(Type::Module(_) | Type::Aggregate(_)))
        )
        || matches!(
            base.resolved_to.as_ref().map(|resolved| &resolved.kind),
            Some(ResolvedKind::Decl | ResolvedKind::ContainerMember)
        )
}

pub(crate) fn resolve_container_member(
    base: &Expr,
    member_name: &str,
    member_span: Span,
    current_module: &ModuleKey,
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if let Some(Value::Type(Type::Module(path))) = base.const_value.as_ref() {
        return resolve_module_member(path, member_name, member_span, module_registry, diagnostics);
    }

    if let Type::Module(path) = &base.ty {
        return resolve_module_member(path, member_name, member_span, module_registry, diagnostics);
    }

    let fallback_base_name = base
        .resolved_to
        .as_ref()
        .map(|resolved| resolved.name.as_str())
        .unwrap_or("<container>");
    let aggregate = match (&base.ty, base.const_value.as_ref()) {
        (Type::Aggregate(aggregate), _) => aggregate,
        (_, Some(Value::Type(Type::Aggregate(aggregate)))) => aggregate,
        _ => {
            diagnostics.push(Diagnostic::error(
                format!("`{fallback_base_name}` is not a container"),
                Some(member_span),
            ));
            return (Type::Unknown, None, None);
        }
    };
    let base_name = if aggregate.name.is_empty() {
        fallback_base_name
    } else {
        aggregate.name.as_str()
    };
    let lookup_module = aggregate.module_key.as_ref().or_else(|| {
        base.resolved_to
            .as_ref()
            .map(|resolved| &resolved.definition_module)
    });
    let lookup_table = match lookup_module {
        Some(module_key) if *module_key == *current_module => Some(decl_table),
        Some(module_key) => module_registry
            .get(&CanonicalPath::new(module_key.clone()))
            .map(|module| &module.decls),
        None => Some(decl_table),
    };
    let Some(lookup_table) = lookup_table else {
        diagnostics.push(Diagnostic::error(
            format!("`{base_name}` is not a known container"),
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(base_decl) = lookup_table.get_by_id(aggregate.decl_id) else {
        diagnostics.push(Diagnostic::error(
            format!("`{base_name}` is not a known container"),
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(member_decl) = lookup_table.resolve_member(base_decl.container_id, member_name) else {
        diagnostics.push(Diagnostic::error(
            format!("container `{base_name}` has no member `{member_name}`"),
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };

    (
        member_decl.ty.clone(),
        member_decl.const_value.clone(),
        Some(Arc::new(ResolvedName {
            name: member_name.to_string(),
            definition_module: member_decl.canonical_path.module.clone(),
            definition_span: member_decl.definition_span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(member_decl.canonical_path.clone()),
        })),
    )
}

pub(crate) fn resolve_current_module_member(
    member_name: &str,
    member_span: Span,
    decl_table: &DeclTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(member_decl) = decl_table.resolve_member(ContainerId(0), member_name) else {
        diagnostics.push(Diagnostic::error(
            format!("module has no member `{member_name}`"),
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };

    (
        member_decl.ty.clone(),
        member_decl.const_value.clone(),
        Some(Arc::new(ResolvedName {
            name: member_name.to_string(),
            definition_module: member_decl.canonical_path.module.clone(),
            definition_span: member_decl.definition_span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(member_decl.canonical_path.clone()),
        })),
    )
}

pub(crate) fn resolve_module_member(
    path: &CanonicalPath,
    member_name: &str,
    member_span: Span,
    module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if let Some(module) = module_registry.get(path)
        && let Some(member) = module.decls.resolve_member(ContainerId(0), member_name)
    {
        return (
            member.ty.clone(),
            member.const_value.clone(),
            Some(Arc::new(ResolvedName {
                name: member_name.to_string(),
                definition_module: member.canonical_path.module.clone(),
                definition_span: member.definition_span,
                kind: ResolvedKind::ContainerMember,
                canonical_path: Some(member.canonical_path.clone()),
            })),
        );
    }

    diagnostics.push(Diagnostic::error(
        format!("module `{}` has no member `{member_name}`", path.mangle()),
        Some(member_span),
    ));
    (Type::Unknown, None, None)
}

pub(crate) fn resolve_direct_call(
    callee: &Expr,
    args: &[Expr],
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
    current_module: &ModuleKey,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(Type, Option<Arc<ResolvedName>>)> {
    if let Some(Value::ExternProc { ty, .. }) = callee.const_value.as_ref() {
        let Type::Proc {
            params,
            return_type,
        } = ty
        else {
            panic!("extern proc value must carry proc type");
        };
        if params.len() != args.len() {
            diagnostics.push(Diagnostic::error(
                format!(
                    "extern proc expects {} arguments but got {}",
                    params.len(),
                    args.len()
                ),
                Some(callee.span),
            ));
            return Some((return_type.as_ref().clone(), None));
        }

        for (arg, param) in args.iter().zip(params) {
            if arg.ty != Type::Unknown
                && !types_compatible_with_value(&param.ty, &arg.ty, arg.const_value.as_ref())
            {
                let message = error_union_message(
                    &param.ty,
                    &arg.ty,
                    nullable_to_nonnullable_message(
                        &param.ty,
                        &arg.ty,
                        format!(
                            "argument for `{}` expects `{}` but got `{}`",
                            param.name,
                            param.ty.display(),
                            arg.ty.display()
                        ),
                    ),
                );
                diagnostics.push(Diagnostic::error(message, Some(arg.span)));
            }
        }

        return Some((return_type.as_ref().clone(), None));
    }
    let proc = find_called_proc_head(callee, heads, module_registry, current_module)?;
    if proc.params.len() != args.len() {
        diagnostics.push(Diagnostic::error(
            format!(
                "proc `{}` expects {} arguments but got {}",
                proc.name,
                proc.params.len(),
                args.len()
            ),
            Some(callee.span),
        ));
        return Some((proc.return_type.clone(), callee.resolved_to.clone()));
    }

    for (arg, param) in args.iter().zip(&proc.params) {
        if arg.ty != Type::Unknown
            && !types_compatible_with_value(&param.binding.ty, &arg.ty, arg.const_value.as_ref())
        {
            let message = error_union_message(
                &param.binding.ty,
                &arg.ty,
                nullable_to_nonnullable_message(
                    &param.binding.ty,
                    &arg.ty,
                    format!(
                        "argument for `{}` expects `{}` but got `{}`",
                        param.binding.name,
                        param.binding.ty.display(),
                        arg.ty.display()
                    ),
                ),
            );
            diagnostics.push(Diagnostic::error(message, Some(arg.span)));
        }
    }

    Some((proc.return_type.clone(), callee.resolved_to.clone()))
}

pub(crate) fn find_called_proc_head<'a>(
    callee: &Expr,
    heads: &'a [&'a DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
) -> Option<&'a ProcHead> {
    if let Some(path) = callee
        .resolved_to
        .as_ref()
        .and_then(|resolved| resolved.canonical_path.as_ref())
    {
        if path.module == *current_module {
            return heads.iter().find_map(|head| match *head {
                DeclHead::Proc(proc) if proc.canonical_path == *path => Some(proc),
                _ => None,
            });
        }
        return module_registry
            .get(&CanonicalPath::new(path.module.clone()))
            .and_then(|module| module.proc_heads.get(path));
    }

    match &callee.kind {
        ExprKind::Name(name) => heads.iter().find_map(|head| match *head {
            DeclHead::Proc(proc) if proc.name == *name => Some(proc),
            _ => None,
        }),
        _ => None,
    }
}

pub(crate) fn find_method_proc_head<'a>(
    base: &Expr,
    method_name: &str,
    current_module: &ModuleKey,
    decl_table: &DeclTable,
    module_registry: &'a ModuleRegistry,
    heads: &'a [&'a DeclHead],
) -> Option<(&'a ProcHead, Arc<ResolvedName>)> {
    let Type::Aggregate(aggregate) = &base.ty else {
        return None;
    };
    let lookup_module = aggregate.module_key.as_ref().or_else(|| {
        base.resolved_to
            .as_ref()
            .map(|resolved| &resolved.definition_module)
    });
    let (lookup_table, proc_heads) = match lookup_module {
        Some(module_key) if *module_key == *current_module => (decl_table, None),
        Some(module_key) => {
            let module = module_registry.get(&CanonicalPath::new(module_key.clone()))?;
            (&module.decls, Some(&module.proc_heads))
        }
        None => (decl_table, None),
    };
    let base_decl = lookup_table.get_by_id(aggregate.decl_id)?;
    let member_decl = lookup_table.resolve_member(base_decl.container_id, method_name)?;
    let proc = if member_decl.canonical_path.module == *current_module {
        heads.iter().find_map(|head| match *head {
            DeclHead::Proc(proc) if proc.canonical_path == member_decl.canonical_path => Some(proc),
            _ => None,
        })?
    } else {
        proc_heads?.get(&member_decl.canonical_path)?
    };
    Some((
        proc,
        Arc::new(ResolvedName {
            name: method_name.to_string(),
            definition_module: member_decl.canonical_path.module.clone(),
            definition_span: member_decl.definition_span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(member_decl.canonical_path.clone()),
        }),
    ))
}
