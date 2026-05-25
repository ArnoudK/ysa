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
    decl_table: &DeclTable,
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
    let specialization_type_args = specialization_type_args(proc, args);
    for (arg, param) in args.iter().zip(&proc.params) {
        let expected_ty = specialization_type_args
            .as_ref()
            .map(|type_args| substitute_type_args(&param.binding.ty, type_args))
            .unwrap_or_else(|| param.binding.ty.clone());
        if arg.ty != Type::Unknown
            && !types_compatible_with_value(&expected_ty, &arg.ty, arg.const_value.as_ref())
        {
            let message = error_union_message(
                &expected_ty,
                &arg.ty,
                nullable_to_nonnullable_message(
                    &expected_ty,
                    &arg.ty,
                    format!(
                        "argument for `{}` expects `{}` but got `{}`",
                        param.binding.name,
                        expected_ty.display(),
                        arg.ty.display()
                    ),
                ),
            );
            diagnostics.push(Diagnostic::error(message, Some(arg.span)));
        }
        validate_protocol_argument(
            arg,
            param,
            proc,
            decl_table,
            heads,
            module_registry,
            current_module,
            diagnostics,
        );
    }
    if !proc.comptime
        && proc
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        let Some(instantiation) = specialization_key_from_type_args(&specialization_type_args)
        else {
            diagnostics.push(Diagnostic::error(
                format!(
                    "generic proc `{}` is runtime-reachable and requires concrete compile-time type arguments",
                    proc.name
                ),
                Some(callee.span),
            ));
            return Some((proc.return_type.clone(), callee.resolved_to.clone()));
        };
        let resolved_to = callee.resolved_to.as_ref().map(|resolved| {
            let mut resolved = resolved.as_ref().clone();
            if let Some(path) = resolved.canonical_path.as_ref() {
                resolved.canonical_path = Some(path.with_instantiation(instantiation.clone()));
            }
            Arc::new(resolved)
        });
        let return_type = specialization_type_args
            .as_ref()
            .map(|type_args| substitute_type_args(&proc.return_type, type_args))
            .unwrap_or_else(|| proc.return_type.clone());
        return Some((return_type, resolved_to));
    }

    Some((proc.return_type.clone(), callee.resolved_to.clone()))
}

fn specialization_type_args(proc: &ProcHead, args: &[Expr]) -> Option<Vec<(String, Type)>> {
    let mut type_args = Vec::new();
    for (param, arg) in proc.params.iter().zip(args) {
        if param.mode != ParamMode::Comptime {
            continue;
        }
        let Some(Value::Type(ty)) = arg.const_value.as_ref() else {
            return None;
        };
        type_args.push((param.binding.name.clone(), ty.clone()));
    }
    Some(type_args)
}

fn specialization_key_from_type_args(type_args: &Option<Vec<(String, Type)>>) -> Option<String> {
    Some(
        type_args
            .as_ref()?
            .iter()
            .map(|(_, ty)| specialization_key_for_type(ty))
            .collect::<Vec<_>>()
            .join(","),
    )
}

fn validate_protocol_argument(
    arg: &Expr,
    param: &ProcParam,
    proc: &ProcHead,
    decl_table: &DeclTable,
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
    current_module: &ModuleKey,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if param.constraints.is_empty() {
        return;
    }
    let Some(Value::Type(actual_ty)) = arg.const_value.as_ref() else {
        return;
    };
    for constraint in &param.constraints {
        let Some(protocol) = find_protocol_for_constraint(
            constraint,
            &proc.canonical_path.module,
            heads,
            module_registry,
            current_module,
        ) else {
            continue;
        };
        validate_protocol_conformance(
            actual_ty,
            protocol,
            arg.span,
            decl_table,
            heads,
            module_registry,
            current_module,
            diagnostics,
        );
    }
}

fn find_protocol_for_constraint<'a>(
    constraint: &ProtocolConstraint,
    proc_module: &ModuleKey,
    heads: &'a [&'a DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
) -> Option<&'a ProtocolDecl> {
    let protocol_decl_id = constraint.protocol_decl_id?;
    if proc_module == current_module {
        return heads.iter().find_map(|head| match *head {
            DeclHead::Protocol(protocol) if protocol.decl_id == protocol_decl_id => Some(protocol),
            _ => None,
        });
    }
    module_registry
        .get(&CanonicalPath::new(proc_module.clone()))
        .and_then(|module| module.protocol_heads.get(&protocol_decl_id))
}

fn validate_protocol_conformance(
    actual_ty: &Type,
    protocol: &ProtocolDecl,
    arg_span: Span,
    decl_table: &DeclTable,
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
    current_module: &ModuleKey,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for required in &protocol.methods {
        let Some(actual) = find_method_for_type(
            actual_ty,
            &required.name,
            decl_table,
            heads,
            module_registry,
            current_module,
        ) else {
            diagnostics.push(Diagnostic::error(
                format!(
                    "type `{}` does not conform to `{}`; missing method `{}`",
                    actual_ty.display(),
                    protocol.name,
                    required.name
                ),
                Some(arg_span),
            ));
            continue;
        };
        if !protocol_method_signature_matches(actual_ty, required, actual) {
            diagnostics.push(Diagnostic::error(
                format!(
                    "type `{}` does not conform to `{}`; method `{}` has an incompatible signature",
                    actual_ty.display(),
                    protocol.name,
                    required.name
                ),
                Some(arg_span),
            ));
        }
    }
}

fn find_method_for_type<'a>(
    actual_ty: &Type,
    method_name: &str,
    decl_table: &'a DeclTable,
    heads: &'a [&'a DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
) -> Option<&'a ProcHead> {
    let Type::Aggregate(aggregate) = actual_ty else {
        return None;
    };
    let module_key = aggregate.module_key.as_ref()?;
    if module_key == current_module {
        let base_decl = decl_table.get_by_id(aggregate.decl_id)?;
        let member_decl = decl_table.resolve_member(base_decl.container_id, method_name)?;
        return heads.iter().find_map(|head| match *head {
            DeclHead::Proc(proc) if proc.canonical_path == member_decl.canonical_path => Some(proc),
            _ => None,
        });
    }
    let module = module_registry.get(&CanonicalPath::new(module_key.clone()))?;
    let base_decl = module.decls.get_by_id(aggregate.decl_id)?;
    let member_decl = module
        .decls
        .resolve_member(base_decl.container_id, method_name)?;
    module.proc_heads.get(&member_decl.canonical_path)
}

fn protocol_method_signature_matches(
    actual_ty: &Type,
    required: &ProcHead,
    actual: &ProcHead,
) -> bool {
    if required.params.len() != actual.params.len() {
        return false;
    }
    for (required_param, actual_param) in required.params.iter().zip(&actual.params) {
        let expected = substitute_protocol_self(&required_param.binding.ty, actual_ty);
        if !types_compatible_with_value(&expected, &actual_param.binding.ty, None) {
            return false;
        }
    }
    let expected_return = substitute_protocol_self(&required.return_type, actual_ty);
    types_compatible_with_value(&expected_return, &actual.return_type, None)
}

fn substitute_protocol_self(ty: &Type, actual_ty: &Type) -> Type {
    match ty {
        Type::Aggregate(aggregate) if aggregate.name == "Self" => actual_ty.clone(),
        Type::Slice {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => Type::Slice {
            element: Arc::new(substitute_protocol_self(element, actual_ty)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            gc_managed,
            allocator,
        } => Type::UnknownArray {
            element: Arc::new(substitute_protocol_self(element, actual_ty)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::FixedArray { element, len } => Type::FixedArray {
            element: Arc::new(substitute_protocol_self(element, actual_ty)),
            len: *len,
        },
        Type::Option(inner) => Type::Option(Arc::new(substitute_protocol_self(inner, actual_ty))),
        Type::ErrorUnion { error, payload } => Type::ErrorUnion {
            error: Arc::new(substitute_protocol_self(error, actual_ty)),
            payload: Arc::new(substitute_protocol_self(payload, actual_ty)),
        },
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => Type::Pointer {
            pointee: Arc::new(substitute_protocol_self(pointee, actual_ty)),
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        Type::Proc {
            params,
            return_type,
        } => Type::Proc {
            params: params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.name.clone(),
                    ty: substitute_protocol_self(&param.ty, actual_ty),
                })
                .collect(),
            return_type: Arc::new(substitute_protocol_self(return_type, actual_ty)),
        },
        other => other.clone(),
    }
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
