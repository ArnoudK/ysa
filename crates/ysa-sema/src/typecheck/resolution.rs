use super::types::{type_mismatch_guidance, types_compatible_with_value};
use super::{
    AggregateType, Arc, CanonicalPath, ContainerId, DeclHead, DeclTable, Diagnostic, Expr,
    ExprAnalysisCtx, ModuleId, ModuleKey, ModuleRegistry, ParamMode, ProcHead, ProcParam,
    ProcTypeParam, ProtocolConstraint, ProtocolDecl, ResolvedKind, ResolvedName, Span,
    SpecializationUse, Type, Value, substitute_type_args,
};
use crate::Visibility;

pub(crate) fn current_module_key(heads: &[DeclHead]) -> ModuleKey {
    let Some(head) = heads.first() else {
        panic!("typecheck invariant violation: cannot infer current module from empty heads");
    };
    head.canonical_module_key()
}

pub(crate) fn can_resolve_container_member(base: &Expr) -> bool {
    matches!(base.ty, Type::Module(_))
        || matches!(
            base.const_value.as_ref(),
            Some(Value::Type(Type::Module(_) | Type::Aggregate(_)))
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

    let display_base_name = base
        .resolved_to
        .as_ref()
        .map_or("<container>", |resolved| resolved.name.as_str());
    let ((Type::Aggregate(aggregate), _) | (_, Some(Value::Type(Type::Aggregate(aggregate))))) =
        (&base.ty, base.const_value.as_ref())
    else {
        diagnostics.push(Diagnostic::not_container(
            display_base_name,
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };
    let base_name = if aggregate.name.is_empty() {
        display_base_name
    } else {
        aggregate.name.as_ref()
    };
    let lookup_module = aggregate.module_key.as_ref().or_else(|| {
        base.resolved_to
            .as_ref()
            .map(|resolved| &resolved.definition_module)
    });
    let lookup_table = match lookup_module {
        Some(module_key) if *module_key == *current_module => Some(decl_table),
        Some(module_key) => module_registry
            .get_by_module_key(module_key)
            .map(|module| &module.decls),
        None => Some(decl_table),
    };
    let Some(lookup_table) = lookup_table else {
        diagnostics.push(Diagnostic::unknown_container(base_name, Some(member_span)));
        return (Type::Unknown, None, None);
    };
    let Some(base_decl) = lookup_table.get_by_id(aggregate.decl_id) else {
        diagnostics.push(Diagnostic::unknown_container(base_name, Some(member_span)));
        return (Type::Unknown, None, None);
    };
    let Some(member_decl) = lookup_table.resolve_member(base_decl.container_id, member_name) else {
        diagnostics.push(Diagnostic::missing_container_member(
            base_name,
            member_name,
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };
    // A generated struct's members are declared in the module that calls the
    // factory, but the factory's module wrote them, so its members' bodies
    // reach each other there too.
    let written_here = aggregate
        .generated_identity
        .as_ref()
        .is_some_and(|identity| identity.module == *current_module);
    let imported = lookup_module.is_some_and(|module| module != current_module) && !written_here;
    if imported && member_decl.visibility == Visibility::Private {
        diagnostics.push(Diagnostic::private_declaration(
            member_decl.canonical_path.module.display(),
            member_name,
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    }

    (
        member_decl.ty.clone(),
        member_decl.const_value.clone(),
        Some(Arc::new(ResolvedName {
            name: member_name.to_string(),
            decl_id: Some(member_decl.decl_id),
            definition_module: member_decl.canonical_path.module.clone(),
            definition_module_id: member_decl.module_id,
            definition_span: member_decl.definition_span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(member_decl.canonical_path.clone()),
        })),
    )
}

pub(crate) fn resolve_current_module_member(
    member_name: &str,
    member_span: Span,
    current_module_id: ModuleId,
    decl_table: &DeclTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(member_decl) = decl_table.resolve_member(ContainerId(0), member_name) else {
        diagnostics.push(Diagnostic::missing_module_member(
            None,
            member_name,
            Some(member_span),
        ));
        return (Type::Unknown, None, None);
    };

    (
        member_decl.ty.clone(),
        member_decl.const_value.clone(),
        Some(Arc::new(ResolvedName {
            name: member_name.to_string(),
            decl_id: Some(member_decl.decl_id),
            definition_module: member_decl.canonical_path.module.clone(),
            definition_module_id: current_module_id,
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
        if member.visibility == Visibility::Private {
            diagnostics.push(Diagnostic::private_declaration(
                member.canonical_path.module.display(),
                member_name,
                Some(member_span),
            ));
            return (Type::Unknown, None, None);
        }
        return (
            member.ty.clone(),
            member.const_value.clone(),
            Some(Arc::new(ResolvedName {
                name: member_name.to_string(),
                decl_id: Some(member.decl_id),
                definition_module: member.canonical_path.module.clone(),
                definition_module_id: module.module_id,
                definition_span: member.definition_span,
                kind: ResolvedKind::ContainerMember,
                canonical_path: Some(member.canonical_path.clone()),
            })),
        );
    }

    diagnostics.push(Diagnostic::missing_module_member(
        Some(path.mangle()),
        member_name,
        Some(member_span),
    ));
    (Type::Unknown, None, None)
}

pub(crate) struct ResolvedCall {
    /// The `ty` component.
    pub ty: Type,
    /// The `const_value` component.
    pub const_value: Option<Value>,
    /// The `resolved_to` component.
    pub resolved_to: Option<Arc<ResolvedName>>,
    /// The `specialization_use` component.
    pub specialization_use: Option<SpecializationUse>,
}

pub(crate) fn resolve_direct_call(
    callee: &Expr,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ResolvedCall> {
    if let Some(Value::ExternProc { ty, .. }) = callee.const_value.as_ref() {
        return Some(resolve_proc_value_call(
            ty,
            callee.span,
            args,
            ysa_diagnostics::CallableKind::ExternProc,
            diagnostics,
        ));
    }
    let (proc, source_module_id) = find_called_proc_definition(
        callee,
        ctx.heads,
        ctx.module_registry,
        ctx.local_module,
        ctx.local_module_id,
    )?;
    if let Some(ty) = specialized_proc_value_type(callee, proc) {
        let mut call = resolve_proc_value_call(
            ty,
            callee.span,
            args,
            ysa_diagnostics::CallableKind::Proc,
            diagnostics,
        );
        call.resolved_to.clone_from(&callee.resolved_to);
        return Some(call);
    }
    if let Some(proc_ref) = resolve_generic_proc_ref_call(proc, callee, args, source_module_id, ctx)
    {
        return Some(proc_ref);
    }
    if proc.params.len() != args.len() {
        diagnostics.push(Diagnostic::call_argument_count_mismatch(
            ysa_diagnostics::CallableKind::Proc,
            Some(proc.name.to_string()),
            proc.params.len(),
            args.len(),
            Some(callee.span),
        ));
        return Some(ResolvedCall {
            ty: proc.return_type.clone(),
            const_value: None,
            resolved_to: callee.resolved_to.clone(),
            specialization_use: None,
        });
    }
    let specialization_type_args = specialization_type_args(proc, args);
    for (arg, param) in args.iter().zip(&proc.params) {
        let expected_ty = specialization_type_args.as_ref().map_or_else(
            || param.binding.ty.clone(),
            |type_args| resolve_specialized_type(&param.binding.ty, type_args, ctx),
        );
        if arg.ty != Type::Unknown
            && !types_compatible_with_value(&expected_ty, &arg.ty, arg.const_value.as_ref())
        {
            let (expected, actual) = Type::display_mismatch(&expected_ty, &arg.ty);
            diagnostics.push(Diagnostic::call_argument_type_mismatch(
                param.binding.name.clone(),
                expected,
                actual,
                type_mismatch_guidance(&expected_ty, &arg.ty, arg.const_value.as_ref()),
                Some(arg.span),
            ));
        }
        let mut protocol_ctx = ProtocolValidationCtx {
            decl_table: ctx.decl_table,
            heads: ctx.heads,
            module_registry: ctx.module_registry,
            current_module: ctx.local_module,
            diagnostics,
        };
        validate_protocol_argument(arg, param, proc, &mut protocol_ctx);
    }
    if !proc.comptime
        && proc
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        return Some(resolve_runtime_generic_call(
            proc,
            callee,
            specialization_type_args.as_deref(),
            source_module_id,
            diagnostics,
            ctx,
        ));
    }

    Some(ResolvedCall {
        ty: proc.return_type.clone(),
        const_value: None,
        resolved_to: callee.resolved_to.clone(),
        specialization_use: None,
    })
}

fn resolve_runtime_generic_call(
    proc: &ProcHead,
    callee: &Expr,
    type_args: Option<&[(String, Type)]>,
    source_module_id: ModuleId,
    diagnostics: &mut Vec<Diagnostic>,
    ctx: &ExprAnalysisCtx<'_>,
) -> ResolvedCall {
    let Some(type_args) = type_args else {
        diagnostics.push(Diagnostic::runtime_generic_requires_type_args(
            proc.name.clone(),
            Some(callee.span),
        ));
        return ResolvedCall {
            ty: proc.return_type.clone(),
            const_value: None,
            resolved_to: callee.resolved_to.clone(),
            specialization_use: None,
        };
    };
    let instantiation = crate::specialization_key_from_type_args(type_args);
    let source_path = proc.canonical_path.clone();
    let instantiated_path = source_path.with_instantiation(instantiation.clone());
    let resolved_to = callee.resolved_to.as_ref().map(|resolved| {
        let mut resolved = resolved.as_ref().clone();
        if let Some(path) = resolved.canonical_path.as_ref() {
            resolved.canonical_path = Some(path.with_instantiation(instantiation.clone()));
        }
        Arc::new(resolved)
    });
    ResolvedCall {
        ty: resolve_specialized_type(&proc.return_type, type_args, ctx),
        const_value: None,
        resolved_to,
        specialization_use: Some(SpecializationUse {
            source: source_path,
            source_module_id,
            source_decl_id: proc.decl_id,
            instantiated: instantiated_path,
            type_args: type_args.to_vec(),
            call_span: callee.span,
        }),
    }
}

fn resolve_proc_value_call(
    ty: &Type,
    callee_span: Span,
    args: &[Expr],
    callable: ysa_diagnostics::CallableKind,
    diagnostics: &mut Vec<Diagnostic>,
) -> ResolvedCall {
    let Type::Proc {
        params,
        return_type,
    } = ty
    else {
        diagnostics.push(Diagnostic::compile_error(
            "compiler resolved a procedure value without a procedure type",
            Some(callee_span),
        ));
        return ResolvedCall {
            ty: Type::Unknown,
            const_value: None,
            resolved_to: None,
            specialization_use: None,
        };
    };
    if params.len() == args.len() {
        for (arg, param) in args.iter().zip(params.iter()) {
            if arg.ty != Type::Unknown
                && !types_compatible_with_value(&param.ty, &arg.ty, arg.const_value.as_ref())
            {
                let (expected, actual) = Type::display_mismatch(&param.ty, &arg.ty);
                diagnostics.push(Diagnostic::call_argument_type_mismatch(
                    param.name.clone(),
                    expected,
                    actual,
                    type_mismatch_guidance(&param.ty, &arg.ty, arg.const_value.as_ref()),
                    Some(arg.span),
                ));
            }
        }
    } else {
        diagnostics.push(Diagnostic::call_argument_count_mismatch(
            callable,
            None,
            params.len(),
            args.len(),
            Some(callee_span),
        ));
    }
    ResolvedCall {
        ty: return_type.as_ref().clone(),
        const_value: None,
        resolved_to: None,
        specialization_use: None,
    }
}

fn resolve_generic_proc_ref_call(
    proc: &ProcHead,
    callee: &Expr,
    args: &[Expr],
    source_module_id: ModuleId,
    ctx: &ExprAnalysisCtx<'_>,
) -> Option<ResolvedCall> {
    if proc.comptime {
        return None;
    }
    let comptime_prefix_len = proc
        .params
        .iter()
        .take_while(|param| param.mode == ParamMode::Comptime)
        .count();
    if comptime_prefix_len == 0 || args.len() != comptime_prefix_len {
        return None;
    }
    let type_args = specialization_type_args(proc, args)?;
    let instantiation = crate::specialization_key_from_type_args(&type_args);
    let source_path = proc.canonical_path.clone();
    let instantiated_path = source_path.with_instantiation(instantiation.clone());
    let resolved_to = callee.resolved_to.as_ref().map(|resolved| {
        let mut resolved = resolved.as_ref().clone();
        if let Some(path) = resolved.canonical_path.as_ref() {
            resolved.canonical_path = Some(path.with_instantiation(instantiation));
        }
        Arc::new(resolved)
    });
    let proc_ty = Type::Proc {
        params: proc
            .params
            .iter()
            .skip(comptime_prefix_len)
            .map(|param| ProcTypeParam {
                name: param.binding.name.clone(),
                ty: resolve_specialized_type(&param.binding.ty, &type_args, ctx),
            })
            .collect(),
        return_type: Arc::new(resolve_specialized_type(&proc.return_type, &type_args, ctx)),
    };
    Some(ResolvedCall {
        ty: proc_ty.clone(),
        const_value: Some(Value::ProcRef {
            canonical_path: instantiated_path.clone(),
            module_id: source_module_id,
            decl_id: proc.decl_id,
            ty: proc_ty,
        }),
        resolved_to,
        specialization_use: Some(SpecializationUse {
            source: source_path,
            source_module_id,
            source_decl_id: proc.decl_id,
            instantiated: instantiated_path,
            type_args,
            call_span: callee.span,
        }),
    })
}

fn resolve_specialized_type(
    ty: &Type,
    type_args: &[(String, Type)],
    ctx: &ExprAnalysisCtx<'_>,
) -> Type {
    let mut ty = substitute_type_args(ty, type_args);
    super::type_lowering::resolve_type_in_scope_with_module(
        &mut ty,
        ctx.current_container_id,
        ctx.heads,
        ctx.decl_table,
        ctx.local_module,
        ctx.module_registry,
    );
    ty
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

struct ProtocolValidationCtx<'a> {
    decl_table: &'a DeclTable,
    heads: &'a [DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &'a ModuleKey,
    diagnostics: &'a mut Vec<Diagnostic>,
}

fn validate_protocol_argument(
    arg: &Expr,
    param: &ProcParam,
    proc: &ProcHead,
    ctx: &mut ProtocolValidationCtx<'_>,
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
            ctx.heads,
            ctx.module_registry,
            ctx.current_module,
        ) else {
            ctx.diagnostics.push(Diagnostic::unknown_protocol(
                &constraint.protocol_name,
                Some(constraint.name.span),
            ));
            continue;
        };
        validate_protocol_conformance(actual_ty, protocol, arg.span, ctx);
    }
}

fn find_protocol_for_constraint<'a>(
    constraint: &ProtocolConstraint,
    proc_module: &ModuleKey,
    heads: &'a [DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
) -> Option<&'a ProtocolDecl> {
    let protocol_decl_id = constraint.protocol_decl_id?;
    let protocol_module = constraint
        .protocol_module_key
        .as_ref()
        .unwrap_or(proc_module);
    if protocol_module == current_module {
        return heads.iter().find_map(|head| match head {
            DeclHead::Protocol(protocol) if protocol.decl_id == protocol_decl_id => {
                Some(protocol.as_ref())
            }
            _ => None,
        });
    }
    module_registry
        .get_by_module_key(protocol_module)
        .and_then(|module| module.protocol_heads.get(protocol_decl_id))
}

fn validate_protocol_conformance(
    actual_ty: &Type,
    protocol: &ProtocolDecl,
    arg_span: Span,
    ctx: &mut ProtocolValidationCtx<'_>,
) {
    for required in &protocol.methods {
        let Some(actual) = find_method_for_type(
            actual_ty,
            &required.name,
            ctx.decl_table,
            ctx.heads,
            ctx.module_registry,
            ctx.current_module,
        ) else {
            ctx.diagnostics.push(Diagnostic::protocol_missing_method(
                actual_ty.display(),
                protocol.name.clone(),
                required.name.clone(),
                Some(arg_span),
            ));
            continue;
        };
        if !protocol_method_signature_matches(actual_ty, required, actual) {
            ctx.diagnostics
                .push(Diagnostic::protocol_method_signature_mismatch(
                    actual_ty.display(),
                    protocol.name.clone(),
                    required.name.clone(),
                    Some(arg_span),
                ));
        }
    }
}

pub(crate) fn find_method_for_type<'a>(
    actual_ty: &Type,
    method_name: &str,
    decl_table: &'a DeclTable,
    heads: &'a [DeclHead],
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
        return heads.iter().find_map(|head| match head {
            DeclHead::Proc(proc) if proc.decl_id == member_decl.decl_id => Some(proc.as_ref()),
            _ => None,
        });
    }
    let module = module_registry.get_by_module_key(module_key)?;
    let base_decl = module.decls.get_by_id(aggregate.decl_id)?;
    let member_decl = module
        .decls
        .resolve_member(base_decl.container_id, method_name)?;
    module.proc_heads.get(member_decl.decl_id)
}

pub(crate) fn protocol_method_signature_matches(
    actual_ty: &Type,
    required: &ProcHead,
    actual: &ProcHead,
) -> bool {
    if required.params.len() != actual.params.len() {
        return false;
    }
    for (required_param, actual_param) in required.params.iter().zip(&actual.params) {
        let expected = substitute_protocol_self(&required_param.binding.ty, actual_ty);
        if !super::types::representation_compatible(&actual_param.binding.ty, &expected) {
            return false;
        }
    }
    let expected_return = substitute_protocol_self(&required.return_type, actual_ty);
    super::types::representation_compatible(&expected_return, &actual.return_type)
}

pub(crate) fn find_protocol_by_identity<'a>(
    protocol: &AggregateType,
    heads: &'a [DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
) -> Option<&'a ProtocolDecl> {
    let module_key = protocol.module_key.as_ref()?;
    if module_key == current_module {
        return heads.iter().find_map(|head| match head {
            DeclHead::Protocol(item) if item.decl_id == protocol.decl_id => Some(item.as_ref()),
            _ => None,
        });
    }
    module_registry
        .get_by_module_key(module_key)
        .and_then(|module| module.protocol_heads.get(protocol.decl_id))
}

pub(crate) fn substitute_protocol_self(ty: &Type, actual_ty: &Type) -> Type {
    match ty {
        Type::Aggregate(aggregate)
            if !aggregate.is_resolved() && aggregate.name.as_ref() == "Self" =>
        {
            actual_ty.clone()
        }
        Type::Slice {
            element,
            zero_terminated,
            mutable,
        } => Type::Slice {
            element: Arc::new(substitute_protocol_self(element, actual_ty)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => Type::UnknownArray {
            element: Arc::new(substitute_protocol_self(element, actual_ty)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        Type::FixedArray { element, len } => Type::FixedArray {
            element: Arc::new(substitute_protocol_self(element, actual_ty)),
            len: *len,
        },
        Type::Option(inner) => Type::Option(Arc::new(substitute_protocol_self(inner, actual_ty))),
        Type::Atomic(inner) => Type::Atomic(Arc::new(substitute_protocol_self(inner, actual_ty))),
        Type::ErrorUnion { error, payload } => Type::ErrorUnion {
            error: Arc::new(substitute_protocol_self(error, actual_ty)),
            payload: Arc::new(substitute_protocol_self(payload, actual_ty)),
        },
        Type::Pointer { pointee, mutable } => Type::Pointer {
            pointee: Arc::new(substitute_protocol_self(pointee, actual_ty)),
            mutable: *mutable,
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
    heads: &'a [DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
    current_module_id: ModuleId,
) -> Option<(&'a ProcHead, ModuleId)> {
    let definition = find_called_proc_definition(
        callee,
        heads,
        module_registry,
        current_module,
        current_module_id,
    )?;
    // A specialization carries its runtime signature. Its declaration ID still
    // names the generic source procedure, whose type parameters are no longer arguments.
    specialized_proc_value_type(callee, definition.0)
        .is_none()
        .then_some(definition)
}

fn find_called_proc_definition<'a>(
    callee: &Expr,
    heads: &'a [DeclHead],
    module_registry: &'a ModuleRegistry,
    current_module: &ModuleKey,
    _current_module_id: ModuleId,
) -> Option<(&'a ProcHead, ModuleId)> {
    if let Some(resolved) = callee.resolved_to.as_ref()
        && let Some(path) = resolved.canonical_path.as_ref()
    {
        let decl_id = resolved.decl_id?;
        if path.module == *current_module {
            return heads.iter().find_map(|head| match head {
                DeclHead::Proc(proc) if proc.decl_id == decl_id => {
                    Some((proc.as_ref(), resolved.definition_module_id))
                }
                _ => None,
            });
        }
        return module_registry
            .get_by_module_key(&path.module)
            .and_then(|module| module.proc_heads.get(decl_id))
            .map(|proc| (proc, resolved.definition_module_id));
    }

    None
}

fn specialized_proc_value_type<'a>(callee: &'a Expr, definition: &ProcHead) -> Option<&'a Type> {
    if definition.comptime
        || !definition
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        return None;
    }
    let Some(Value::ProcRef {
        canonical_path, ty, ..
    }) = callee.const_value.as_ref()
    else {
        return None;
    };
    let Type::Proc { params, .. } = ty else {
        return None;
    };
    (canonical_path.instantiation.is_some()
        && !params.iter().any(|param| param.ty.is_compile_time_only()))
    .then_some(ty)
}

pub(crate) fn find_method_proc_head(
    base: &Expr,
    method_name: &str,
    ctx: &ExprAnalysisCtx<'_>,
    method_span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(ProcHead, Arc<ResolvedName>)> {
    let ExprAnalysisCtx {
        current_proc,
        local_module: current_module,
        decl_table,
        module_registry,
        heads,
        ..
    } = *ctx;
    let Type::Aggregate(aggregate) = &base.ty else {
        return None;
    };

    if aggregate.module_key.is_none()
        && current_proc.is_some()
        && let Some((method, method_module_id)) = find_protocol_method_for_type_parameter(
            aggregate,
            method_name,
            ctx,
            method_span,
            diagnostics,
        )
    {
        let resolved_to = Arc::new(ResolvedName {
            name: method_name.to_string(),
            decl_id: Some(method.decl_id),
            definition_module: method.canonical_path.module.clone(),
            definition_module_id: method_module_id,
            definition_span: method.source_name.span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(method.canonical_path.clone()),
        });
        return Some((method, resolved_to));
    }

    let lookup_module = aggregate.module_key.as_ref().or_else(|| {
        base.resolved_to
            .as_ref()
            .map(|resolved| &resolved.definition_module)
    });
    let (lookup_table, proc_heads) = match lookup_module {
        Some(module_key) if *module_key == *current_module => (decl_table, None),
        Some(module_key) => {
            let module = module_registry.get_by_module_key(module_key)?;
            (&module.decls, Some(&module.proc_heads))
        }
        None => (decl_table, None),
    };
    let base_decl = lookup_table.get_by_id(aggregate.decl_id)?;
    let member_decl = lookup_table.resolve_member(base_decl.container_id, method_name)?;
    let proc = if member_decl.canonical_path.module == *current_module {
        heads.iter().find_map(|head| match head {
            DeclHead::Proc(proc) if proc.decl_id == member_decl.decl_id => Some(proc),
            _ => None,
        })?
    } else {
        proc_heads?.get(member_decl.decl_id)?
    };
    Some((
        proc.clone(),
        Arc::new(ResolvedName {
            name: method_name.to_string(),
            decl_id: Some(member_decl.decl_id),
            definition_module: member_decl.canonical_path.module.clone(),
            definition_module_id: member_decl.module_id,
            definition_span: member_decl.definition_span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(member_decl.canonical_path.clone()),
        }),
    ))
}

fn find_protocol_method_for_type_parameter(
    aggregate: &AggregateType,
    method_name: &str,
    ctx: &ExprAnalysisCtx<'_>,
    method_span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(ProcHead, ModuleId)> {
    let current_proc = ctx.current_proc?;
    let param = current_proc.params.iter().find(|param| {
        param.binding.name.as_str() == aggregate.name.as_ref() && !param.constraints.is_empty()
    })?;

    let mut selected = None;
    for constraint in &param.constraints {
        let Some(protocol) = find_protocol_for_constraint(
            constraint,
            &current_proc.canonical_path.module,
            ctx.heads,
            ctx.module_registry,
            ctx.local_module,
        ) else {
            continue;
        };
        let Some(method) = protocol
            .methods
            .iter()
            .find(|method| method.name == method_name)
        else {
            continue;
        };
        if selected.is_some() {
            diagnostics.push(Diagnostic::compile_error(
                format!(
                    "method `{method_name}` is ambiguous between the protocol constraints on `{}`",
                    aggregate.name
                ),
                Some(method_span),
            ));
            return None;
        }
        let actual_ty = Type::Aggregate(aggregate.clone());
        let mut specialized = method.clone();
        for method_param in &mut specialized.params {
            method_param.binding.ty =
                substitute_protocol_self(&method_param.binding.ty, &actual_ty);
        }
        specialized.return_type = substitute_protocol_self(&specialized.return_type, &actual_ty);
        selected = Some((specialized, ctx.local_module_id));
    }
    selected
}
