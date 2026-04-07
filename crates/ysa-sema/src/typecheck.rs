use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

use crate::{
    builtins::resolve_import_target,
    comptime::format_comptime_arg_syntax,
    decls::resolve_type_in_heads,
    elaboration::elaborated_containers,
    layout::{
        collect_struct_table_from_heads, elaborated_heads, validate_struct_layouts_from_heads,
    },
    *,
};

#[derive(Clone, Debug)]
struct BindingInfo {
    ty: Type,
    mutable: bool,
    const_value: Option<Value>,
    definition_span: Span,
}

struct ScopeStack {
    scopes: Vec<HashMap<String, BindingInfo>>,
}

#[derive(Default)]
struct Analyzer {
    next_expr_id: u32,
    expr_facts: Vec<ExprFact>,
    diagnostics: Vec<Diagnostic>,
}

struct BodyAnalysisCtx<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    heads: &'a [&'a DeclHead],
    module_registry: &'a ModuleRegistry,
    return_type: &'a Type,
    give_type: Option<&'a Type>,
    current_container_id: ContainerId,
    current_proc_decl_id: DeclId,
    runtime_lowerable: bool,
}

struct ConstAnalysisResult {
    decl: ConstDecl,
    diagnostics: Vec<Diagnostic>,
}

fn classify_runtime_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime {
        ParamMode::Comptime
    } else {
        match ty {
            Type::Type | Type::Allocator | Type::Abi | Type::Proc { .. } => ParamMode::Comptime,
            _ => ParamMode::Runtime,
        }
    }
}

fn resolve_type_in_scope(
    ty: &mut Type,
    container_id: ContainerId,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    let local_module = heads
        .first()
        .map(|head| head.canonical_module_key())
        .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string()));
    resolve_type_in_heads(ty, container_id, heads);
    let mut visiting = HashSet::new();
    resolve_type_aliases(
        ty,
        container_id,
        decl_table,
        &local_module,
        module_registry,
        &mut visiting,
    );
}

fn lower_type_in_scope(
    ty: &syntax::TypeSyntax,
    container_id: ContainerId,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Type {
    let local_module = heads
        .first()
        .map(|head| head.canonical_module_key())
        .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string()));
    match ty {
        syntax::TypeSyntax::Named { .. } => {
            let mut lowered = lower_type(ty);
            resolve_type_in_scope(
                &mut lowered,
                container_id,
                heads,
                decl_table,
                module_registry,
            );
            lowered
        }
        syntax::TypeSyntax::Call { callee, args, .. } => {
            let mut lowered =
                Type::Aggregate(AggregateType::unresolved(resolve_type_call_display(
                    callee,
                    args,
                    container_id,
                    decl_table,
                    &local_module,
                    module_registry,
                )));
            resolve_type_in_scope(
                &mut lowered,
                container_id,
                heads,
                decl_table,
                module_registry,
            );
            lowered
        }
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => lower_builtin_type_in_scope(
            &builtin.name,
            args,
            container_id,
            heads,
            decl_table,
            module_registry,
        ),
        syntax::TypeSyntax::Path { segments, .. } => lower_qualified_type_path(
            segments,
            container_id,
            decl_table,
            &local_module,
            module_registry,
        ),
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            ..
        } => Type::Slice {
            element: Arc::new(lower_type_in_scope(
                element,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
            zero_terminated: *zero_terminated,
            gc_managed: allocator
                .as_ref()
                .and_then(|expr| allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_ref()
                .and_then(|expr| allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)),
        },
        syntax::TypeSyntax::ManyPointer {
            element,
            allocator,
            zero_terminated,
            ..
        } => Type::ManyPointer {
            element: Arc::new(lower_type_in_scope(
                element,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
            zero_terminated: *zero_terminated,
            gc_managed: allocator
                .as_ref()
                .and_then(|expr| allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_ref()
                .and_then(|expr| allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)),
        },
        syntax::TypeSyntax::Option { inner, .. } => Type::Option(Arc::new(lower_type_in_scope(
            inner,
            container_id,
            heads,
            decl_table,
            module_registry,
        ))),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Type::ErrorUnion {
            error: Arc::new(lower_type_in_scope(
                error,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
            payload: Arc::new(lower_type_in_scope(
                payload,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
        },
        syntax::TypeSyntax::Pointer {
            pointee,
            mutable,
            allocator,
            ..
        } => Type::Pointer {
            pointee: Arc::new(lower_type_in_scope(
                pointee,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
            mutable: *mutable,
            gc_managed: allocator
                .as_ref()
                .and_then(|expr| allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_ref()
                .and_then(|expr| allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)),
        },
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => Type::Proc {
            params: params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.name.clone(),
                    ty: lower_type_in_scope(
                        &param.ty,
                        container_id,
                        heads,
                        decl_table,
                        module_registry,
                    ),
                })
                .collect(),
            return_type: Arc::new(
                return_type
                    .as_ref()
                    .map(|ty| {
                        lower_type_in_scope(ty, container_id, heads, decl_table, module_registry)
                    })
                    .unwrap_or(Type::Unit),
            ),
        },
    }
}

fn lower_type_expr_argument(
    expr: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    let local_module = heads
        .first()
        .map(|head| head.canonical_module_key())
        .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string()));
    match expr {
        syntax::ExprSyntax::Name(name) => Some(lower_type_in_scope(
            &syntax::TypeSyntax::Named {
                name: name.name.clone(),
                span: name.span,
            },
            container_id,
            heads,
            decl_table,
            module_registry,
        )),
        syntax::ExprSyntax::Field(_, _) => expr_type_path_segments(expr).map(|segments| {
            lower_qualified_type_path(
                &segments,
                container_id,
                decl_table,
                &local_module,
                module_registry,
            )
        }),
        syntax::ExprSyntax::Call(callee, args) => match callee.as_ref() {
            syntax::ExprSyntax::Builtin(builtin) if builtin.name == "This" && args.is_empty() => {
                let expr = Expr {
                    expr_id: ExprId(u32::MAX),
                    span: builtin.span,
                    kind: ExprKind::Builtin("This".to_string()),
                    ty: Type::Unknown,
                    const_value: None,
                    resolved_to: None,
                };
                let (ty, value, _) = evaluate_builtin_call(
                    &expr,
                    &[],
                    &local_module,
                    container_id,
                    heads,
                    module_registry,
                    &mut Vec::new(),
                );
                match value {
                    Some(Value::Type(ty)) if matches!(ty, Type::Module(_) | Type::Aggregate(_)) => {
                        Some(ty)
                    }
                    _ if ty == Type::Type => None,
                    _ => None,
                }
            }
            _ => {
                let callee_segments = expr_type_path_segments(callee)?;
                let mut lowered =
                    Type::Aggregate(AggregateType::unresolved(resolve_type_call_display(
                        &callee_segments,
                        args,
                        container_id,
                        decl_table,
                        &local_module,
                        module_registry,
                    )));
                resolve_type_in_scope(
                    &mut lowered,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
                Some(lowered)
            }
        },
        syntax::ExprSyntax::Type(ty) => Some(lower_type_in_scope(
            ty,
            container_id,
            heads,
            decl_table,
            module_registry,
        )),
        _ => None,
    }
}

fn expr_type_path_segments(expr: &syntax::ExprSyntax) -> Option<Vec<syntax::NameExprSyntax>> {
    match expr {
        syntax::ExprSyntax::Name(name) => Some(vec![name.clone()]),
        syntax::ExprSyntax::Field(base, field) => {
            let mut segments = expr_type_path_segments(base)?;
            segments.push(field.clone());
            Some(segments)
        }
        _ => None,
    }
}

fn resolve_type_call_display(
    callee: &[syntax::NameExprSyntax],
    args: &[syntax::ExprSyntax],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> String {
    let callee_name = callee
        .iter()
        .map(|segment| segment.name.as_str())
        .collect::<Vec<_>>()
        .join(".");
    let proc_name = resolve_proc_canonical_path_from_segments(
        callee,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )
    .map(|path| path.segments.join("."))
    .unwrap_or(callee_name);
    format!(
        "{}({})",
        proc_name,
        args.iter()
            .map(format_comptime_arg_syntax)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn lower_builtin_type_syntax(name: &str, _args: &[syntax::ExprSyntax]) -> Type {
    match name {
        _ => Type::Unknown,
    }
}

fn lower_builtin_type_in_scope(
    name: &str,
    _args: &[syntax::ExprSyntax],
    _container_id: ContainerId,
    _heads: &[&DeclHead],
    _decl_table: &DeclTable,
    _module_registry: &ModuleRegistry,
) -> Type {
    match name {
        _ => Type::Unknown,
    }
}

fn allocator_kind_from_type_expr(expr: &Option<syntax::ExprSyntax>) -> Option<AllocatorKind> {
    match expr.as_ref()? {
        syntax::ExprSyntax::InferredMember(name) => allocator_kind_for_member(&name.name),
        _ => None,
    }
}

fn allocator_kind_from_type_expr_in_scope(
    expr: Option<&syntax::ExprSyntax>,
    container_id: ContainerId,
    decl_table: &DeclTable,
) -> Option<AllocatorKind> {
    match expr? {
        syntax::ExprSyntax::InferredMember(name) => allocator_kind_for_member(&name.name),
        syntax::ExprSyntax::Name(name) => decl_table
            .resolve_in_scope(container_id, &name.name)
            .and_then(|decl| decl.const_value.as_ref())
            .and_then(|value| match value {
                Value::Allocator(allocator) => Some(*allocator),
                _ => None,
            }),
        _ => None,
    }
}

fn resolve_proc_canonical_path_from_segments(
    segments: &[syntax::NameExprSyntax],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<CanonicalPath> {
    let first = segments.first()?;
    let mut member_decl = decl_table.resolve_in_scope(container_id, &first.name)?;
    if segments.len() == 1 {
        return Some(member_decl.canonical_path.clone());
    }

    let mut current_ty = member_decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| member_decl.ty.clone());
    let mut current_module = member_decl.canonical_path.module.clone();

    for segment in &segments[1..] {
        member_decl = match &current_ty {
            Type::Module(path) => module_registry
                .get(path)
                .and_then(|module| module.decls.resolve_member(ContainerId(0), &segment.name)),
            Type::Aggregate(aggregate) => {
                let module_key = aggregate
                    .module_key
                    .clone()
                    .unwrap_or_else(|| current_module.clone());
                let lookup = if &module_key == local_module {
                    Some(decl_table)
                } else {
                    module_registry
                        .get(&CanonicalPath::new(module_key))
                        .map(|module| &module.decls)
                };
                lookup.and_then(|lookup| {
                    lookup
                        .get_by_id(aggregate.decl_id)
                        .and_then(|decl| lookup.resolve_member(decl.container_id, &segment.name))
                })
            }
            _ => None,
        }?;

        current_module = member_decl.canonical_path.module.clone();
        current_ty = member_decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| member_decl.ty.clone());
    }

    Some(member_decl.canonical_path.clone())
}

fn lower_qualified_type_path(
    segments: &[syntax::NameExprSyntax],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Type {
    let Some(first) = segments.first() else {
        return Type::Unknown;
    };
    let Some(base_decl) = decl_table.resolve_in_scope(container_id, &first.name) else {
        return Type::Aggregate(AggregateType::unresolved(
            segments
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
        ));
    };

    let mut current_ty = match base_decl.const_value.as_ref() {
        Some(Value::Type(ty)) => ty.clone(),
        _ => base_decl.ty.clone(),
    };
    let mut current_module = base_decl.canonical_path.module.clone();

    for segment in &segments[1..] {
        let member_decl = match &current_ty {
            Type::Module(path) => module_registry
                .get(path)
                .and_then(|module| module.decls.resolve_member(ContainerId(0), &segment.name)),
            Type::Aggregate(aggregate) => {
                let module_key = aggregate
                    .module_key
                    .clone()
                    .unwrap_or_else(|| current_module.clone());
                let lookup = if &module_key == local_module {
                    Some(decl_table)
                } else {
                    module_registry
                        .get(&CanonicalPath::new(module_key))
                        .map(|module| &module.decls)
                };
                lookup.and_then(|lookup| {
                    lookup
                        .get_by_id(aggregate.decl_id)
                        .and_then(|decl| lookup.resolve_member(decl.container_id, &segment.name))
                })
            }
            _ => None,
        };
        let Some(member_decl) = member_decl else {
            return Type::Unknown;
        };
        current_module = member_decl.canonical_path.module.clone();
        current_ty = match member_decl.const_value.as_ref() {
            Some(Value::Type(ty)) => ty.clone(),
            _ => member_decl.ty.clone(),
        };
    }

    current_ty
}

fn resolve_type_aliases(
    ty: &mut Type,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
    visiting: &mut HashSet<DeclId>,
) {
    match ty {
        Type::Slice { element, .. } | Type::Option(element) => {
            resolve_type_aliases(
                Arc::make_mut(element),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::ErrorUnion { error, payload } => {
            resolve_type_aliases(
                Arc::make_mut(error),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
            resolve_type_aliases(
                Arc::make_mut(payload),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Pointer { pointee, .. } => {
            resolve_type_aliases(
                Arc::make_mut(pointee),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Aggregate(aggregate) if !aggregate.is_resolved() => {
            if let Some(canonical_name) = canonicalize_unresolved_type_call_name(
                &aggregate.name,
                container_id,
                decl_table,
                local_module,
                module_registry,
            ) {
                aggregate.name = canonical_name;
            }
            let decl = decl_table.resolve_in_scope(container_id, &aggregate.name);
            if decl.is_none()
                && let Some(segments) = split_top_level_qualified_name(&aggregate.name)
            {
                let segments = segments
                    .into_iter()
                    .map(|name| syntax::NameExprSyntax {
                        name,
                        span: Span::new(0, 0),
                    })
                    .collect::<Vec<_>>();
                let mut replacement = lower_qualified_type_path(
                    &segments,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                );
                resolve_type_aliases(
                    &mut replacement,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                    visiting,
                );
                *ty = replacement;
                return;
            }
            let Some(decl) = decl else {
                return;
            };
            if !visiting.insert(decl.decl_id) {
                return;
            }
            let replacement = match decl.const_value.as_ref() {
                Some(Value::Type(ty)) => Some(ty.clone()),
                _ => match &decl.ty {
                    Type::Aggregate(resolved) => Some(Type::Aggregate(resolved.clone())),
                    _ => None,
                },
            };
            if let Some(mut replacement) = replacement {
                resolve_type_aliases(
                    &mut replacement,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                    visiting,
                );
                *ty = replacement;
            }
            visiting.remove(&decl.decl_id);
        }
        _ => {}
    }
}

fn canonicalize_unresolved_type_call_name(
    name: &str,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<String> {
    let open = name.find('(')?;
    let close = name.rfind(')')?;
    if close < open {
        return None;
    }
    let callee = &name[..open];
    let args = &name[open + 1..close];
    let segments = split_top_level_qualified_name(callee)?
        .into_iter()
        .map(|segment| syntax::NameExprSyntax {
            name: segment,
            span: Span::new(0, 0),
        })
        .collect::<Vec<_>>();
    let canonical = resolve_proc_canonical_path_from_segments(
        &segments,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )?;
    Some(format!("{}({args})", canonical.segments.join(".")))
}

fn split_top_level_qualified_name(name: &str) -> Option<Vec<String>> {
    let mut depth = 0usize;
    let mut current = String::new();
    let mut segments = Vec::new();
    let mut saw_separator = false;

    for ch in name.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '.' if depth == 0 => {
                if current.is_empty() {
                    return None;
                }
                saw_separator = true;
                segments.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }

    if current.is_empty() {
        return None;
    }
    segments.push(current);
    saw_separator.then_some(segments)
}

fn resolve_proc_head_types(
    head: &ProcHead,
    current_container_id: ContainerId,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let mut resolved = head.clone();
    for param in &mut resolved.params {
        resolve_type_in_scope(
            &mut param.binding.ty,
            current_container_id,
            heads,
            decl_table,
            module_registry,
        );
        param.mode = classify_runtime_param_mode(resolved.comptime, &param.binding.ty);
    }
    resolve_type_in_scope(
        &mut resolved.return_type,
        current_container_id,
        heads,
        decl_table,
        module_registry,
    );
    resolved
}

fn normalize_proc_body_types(
    proc: &mut ProcDecl,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    for param in &mut proc.params {
        resolve_type_in_scope(
            &mut param.binding.ty,
            proc.container_id,
            heads,
            decl_table,
            module_registry,
        );
    }
    resolve_type_in_scope(
        &mut proc.return_type,
        proc.container_id,
        heads,
        decl_table,
        module_registry,
    );
    normalize_block_types(&mut proc.body, proc.container_id, heads, decl_table, module_registry);
}

fn normalize_block_types(
    block: &mut Block,
    container_id: ContainerId,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    for statement in &mut block.statements {
        match statement {
            Stmt::Bind { binding, value, .. } => {
                resolve_type_in_scope(
                    &mut binding.ty,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
            }
            Stmt::Assign { target, value, .. } => {
                resolve_type_in_scope(
                    &mut target.ty,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
            }
            Stmt::Match { value, arms, .. } => {
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
                for arm in arms {
                    normalize_block_types(
                        &mut arm.block,
                        container_id,
                        heads,
                        decl_table,
                        module_registry,
                    );
                }
            }
            Stmt::For(for_stmt) => {
                match &mut for_stmt.source {
                    ForSource::Slice { value, element_ty } => {
                        normalize_expr_types(
                            value,
                            container_id,
                            heads,
                            decl_table,
                            module_registry,
                        );
                        resolve_type_in_scope(
                            element_ty,
                            container_id,
                            heads,
                            decl_table,
                            module_registry,
                        );
                    }
                    ForSource::Range { start, end, ty, .. } => {
                        normalize_expr_types(
                            start,
                            container_id,
                            heads,
                            decl_table,
                            module_registry,
                        );
                        normalize_expr_types(end, container_id, heads, decl_table, module_registry);
                        resolve_type_in_scope(ty, container_id, heads, decl_table, module_registry);
                    }
                }
                normalize_block_types(
                    &mut for_stmt.body,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
            }
            Stmt::While(while_stmt) => {
                normalize_expr_types(
                    &mut while_stmt.condition,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
                normalize_block_types(
                    &mut while_stmt.body,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
            }
            Stmt::Give { value, .. } | Stmt::Expr(value) => {
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    normalize_expr_types(value, container_id, heads, decl_table, module_registry);
                }
            }
        }
    }
}

fn normalize_expr_types(
    expr: &mut Expr,
    container_id: ContainerId,
    heads: &[&DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    resolve_type_in_scope(
        &mut expr.ty,
        container_id,
        heads,
        decl_table,
        module_registry,
    );
    match &mut expr.kind {
        ExprKind::StructTypeLiteral(fields) => {
            for field in fields {
                resolve_type_in_scope(
                    &mut field.ty,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
            }
        }
        ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                normalize_expr_types(
                    &mut field.value,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
            }
        }
        ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
            }
        }
        ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner) => {
            normalize_expr_types(inner, container_id, heads, decl_table, module_registry);
        }
        ExprKind::Field(base, _) => {
            normalize_expr_types(base, container_id, heads, decl_table, module_registry);
        }
        ExprKind::SliceIndex(base, index) => {
            normalize_expr_types(base, container_id, heads, decl_table, module_registry);
            normalize_expr_types(index, container_id, heads, decl_table, module_registry);
        }
        ExprKind::Call(callee, args) => {
            normalize_expr_types(callee, container_id, heads, decl_table, module_registry);
            for arg in args {
                normalize_expr_types(arg, container_id, heads, decl_table, module_registry);
            }
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            normalize_expr_types(lhs, container_id, heads, decl_table, module_registry);
            normalize_expr_types(rhs, container_id, heads, decl_table, module_registry);
        }
        ExprKind::Catch {
            expr: inner,
            binding,
            block,
        } => {
            normalize_expr_types(inner, container_id, heads, decl_table, module_registry);
            if let Some(binding) = binding {
                resolve_type_in_scope(
                    &mut binding.ty,
                    container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
            }
            normalize_block_types(block, container_id, heads, decl_table, module_registry);
        }
        ExprKind::Int(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => {}
    }
}

fn collect_proc_syntax_map<'a>(
    module: &'a syntax::ModuleSyntax,
    root_path: &CanonicalPath,
) -> HashMap<CanonicalPath, &'a syntax::ProcSyntax> {
    let mut map = HashMap::new();
    collect_proc_syntax_map_from_items(&module.items, root_path, &mut map);
    map
}

fn collect_proc_syntax_map_from_items<'a>(
    items: &'a [syntax::ItemSyntax],
    parent_path: &CanonicalPath,
    map: &mut HashMap<CanonicalPath, &'a syntax::ProcSyntax>,
) {
    for item in items {
        match item {
            syntax::ItemSyntax::Directive(_) => {}
            syntax::ItemSyntax::Proc(proc) => {
                map.insert(parent_path.child(&proc.name), proc);
            }
            syntax::ItemSyntax::Struct(item) => {
                let path = parent_path.child(&item.name);
                for member in &item.members {
                    if let syntax::StructMemberSyntax::Item(item) = member {
                        collect_proc_syntax_map_from_items(std::slice::from_ref(item), &path, map);
                    }
                }
            }
            syntax::ItemSyntax::Tag(_)
            | syntax::ItemSyntax::Error(_)
            | syntax::ItemSyntax::Const(_) => {}
        }
    }
}

fn collect_const_syntax_map<'a>(
    module: &'a syntax::ModuleSyntax,
    root_path: &CanonicalPath,
) -> HashMap<CanonicalPath, &'a syntax::ConstSyntax> {
    let mut map = HashMap::new();
    collect_const_syntax_map_from_items(&module.items, root_path, &mut map);
    map
}

fn collect_const_syntax_map_from_items<'a>(
    items: &'a [syntax::ItemSyntax],
    parent_path: &CanonicalPath,
    map: &mut HashMap<CanonicalPath, &'a syntax::ConstSyntax>,
) {
    for item in items {
        match item {
            syntax::ItemSyntax::Directive(_) => {}
            syntax::ItemSyntax::Const(item) => {
                map.insert(parent_path.child(&item.name), item);
            }
            syntax::ItemSyntax::Struct(item) => {
                let path = parent_path.child(&item.name);
                for member in &item.members {
                    if let syntax::StructMemberSyntax::Item(item) = member {
                        collect_const_syntax_map_from_items(std::slice::from_ref(item), &path, map);
                    }
                }
            }
            syntax::ItemSyntax::Proc(_)
            | syntax::ItemSyntax::Tag(_)
            | syntax::ItemSyntax::Error(_) => {}
        }
    }
}

pub fn typecheck_elaborated_module(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    let heads = elaborated_heads(elaborated);
    let mut decl_table = collect_decl_table(&heads);
    let head_refs = heads.iter().collect::<Vec<_>>();
    let mut diagnostics = validate_struct_layouts_from_heads(head_refs.iter().copied());
    let mut struct_table = collect_struct_table_from_heads(head_refs.iter().copied());
    for module in module_registry.values() {
        for info in module.structs.iter() {
            struct_table.insert(info.clone());
        }
    }
    let mut decls = Vec::with_capacity(heads.len());
    let source_const_syntaxes = collect_const_syntax_map(syntax_module, &elaborated.canonical_path);
    let source_proc_syntaxes = collect_proc_syntax_map(syntax_module, &elaborated.canonical_path);
    let generated_const_syntaxes = elaborated
        .generated_decls
        .iter()
        .filter_map(|decl| match (&decl.head, &decl.syntax) {
            (DeclHead::Const(head), Some(GeneratedDeclSyntax::Const(syntax))) => {
                Some((head.canonical_path.clone(), syntax))
            }
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    let generated_proc_syntaxes = elaborated
        .generated_decls
        .iter()
        .filter_map(|decl| match (&decl.head, &decl.syntax) {
            (DeclHead::Proc(head), Some(GeneratedDeclSyntax::Proc(syntax))) => {
                Some((head.canonical_path.clone(), syntax))
            }
            _ => None,
        })
        .collect::<HashMap<_, _>>();

    let mut typed_consts = HashMap::new();
    for head in &heads {
        if let DeclHead::Const(const_head) = head {
            let Some(const_syntax) = source_const_syntaxes
                .get(&const_head.canonical_path)
                .copied()
                .or_else(|| generated_const_syntaxes.get(&const_head.canonical_path).copied())
            else {
                typed_consts.insert(
                    const_head.decl_id,
                    ConstDecl {
                        decl_id: const_head.decl_id,
                        container_id: const_head.container_id,
                        canonical_path: const_head.canonical_path.clone(),
                        name: const_head.name.clone(),
                        definition_span: const_head.definition_span,
                        note: const_head.note.clone(),
                        ty: Type::Unknown,
                        value: Expr {
                            expr_id: ExprId(0),
                            span: const_head.definition_span,
                            kind: ExprKind::Int(0),
                            ty: Type::Unknown,
                            const_value: None,
                            resolved_to: None,
                        },
                    },
                );
                continue;
            };
            let ConstAnalysisResult {
                decl,
                diagnostics: const_diagnostics,
            } = analyze_const_decl(
                const_syntax,
                const_head,
                &struct_table,
                &decl_table,
                &head_refs,
                module_registry,
            );
            diagnostics.extend(const_diagnostics);
            decl_table.insert(DeclInfo {
                decl_id: decl.decl_id,
                name: decl.name.clone(),
                owner_container_id: decl.container_id,
                container_id: decl.container_id,
                definition_span: decl.definition_span,
                canonical_path: decl.canonical_path.clone(),
                ty: decl.ty.clone(),
                const_value: decl.value.const_value.clone(),
            });
            typed_consts.insert(decl.decl_id, decl);
        }
    }

    let resolved_heads = heads
        .iter()
        .map(|head| match head {
            DeclHead::Proc(proc) => DeclHead::Proc(resolve_proc_head_types(
                proc,
                proc.container_id,
                &heads.iter().collect::<Vec<_>>(),
                &decl_table,
                module_registry,
            )),
            other => other.clone(),
        })
        .collect::<Vec<_>>();
    let head_refs = resolved_heads.iter().collect::<Vec<_>>();
    decl_table = collect_decl_table(head_refs.iter().copied());
    for typed_const in typed_consts.values() {
        decl_table.insert(DeclInfo {
            decl_id: typed_const.decl_id,
            name: typed_const.name.clone(),
            owner_container_id: typed_const.container_id,
            container_id: typed_const.container_id,
            definition_span: typed_const.definition_span,
            canonical_path: typed_const.canonical_path.clone(),
            ty: typed_const.ty.clone(),
            const_value: typed_const.value.const_value.clone(),
        });
    }

    for head in &resolved_heads {
        match head {
            DeclHead::Struct(item) => decls.push(Decl::Struct(item.clone())),
            DeclHead::Const(head) => {
                if let Some(decl) = typed_consts.remove(&head.decl_id) {
                    decls.push(Decl::Const(decl));
                }
            }
            DeclHead::Proc(head) => {
                let Some(proc_syntax) = source_proc_syntaxes
                    .get(&head.canonical_path)
                    .copied()
                    .or_else(|| generated_proc_syntaxes.get(&head.canonical_path).copied())
                else {
                    let mut proc = ProcDecl {
                        decl_id: head.decl_id,
                        container_id: head.container_id,
                        canonical_path: head.canonical_path.clone(),
                        name: head.name.clone(),
                        definition_span: head.definition_span,
                        note: head.note.clone(),
                        comptime: head.comptime,
                        params: head.params.clone(),
                        return_type: head.return_type.clone(),
                        body: Block {
                            statements: Vec::new(),
                        },
                    };
                    normalize_proc_body_types(
                        &mut proc,
                        &head_refs,
                        &decl_table,
                        module_registry,
                    );
                    decls.push(Decl::Proc(proc));
                    continue;
                };
                let ProcBodyResult {
                    mut proc,
                    diagnostics: body_diagnostics,
                    ..
                } = analyze_proc_body(
                    proc_syntax,
                    head,
                    &struct_table,
                    &decl_table,
                    &head_refs,
                    module_registry,
                );
                diagnostics.extend(body_diagnostics);
                normalize_proc_body_types(&mut proc, &head_refs, &decl_table, module_registry);
                decls.push(Decl::Proc(proc));
            }
        }
    }

    TypedModule {
        module: SemanticModule {
            module_id: elaborated.module_id,
            module_key: elaborated.module_key.clone(),
            canonical_path: elaborated.canonical_path.clone(),
            root_container: elaborated.root_container,
            package: elaborated.package.clone(),
            containers: elaborated_containers(elaborated),
            decls,
        },
        diagnostics,
    }
}

pub fn analyze_proc_body(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let mut analyzer = Analyzer::default();
    let mut env = ScopeStack::new();

    for param in &head.params {
        env.insert(
            param.binding.name.clone(),
            BindingInfo {
                ty: param.binding.ty.clone(),
                mutable: param.binding.mutable,
                const_value: None,
                definition_span: param.binding.definition_span,
            },
        );
    }

    let body = analyzer.analyze_block(
        &proc.body,
        &BodyAnalysisCtx {
            struct_table,
            decl_table,
            heads,
            module_registry,
            return_type: &head.return_type,
            give_type: None,
            current_container_id: head.container_id,
            current_proc_decl_id: head.decl_id,
            runtime_lowerable: proc_is_runtime_lowerable(head),
        },
        &mut env,
    );
    ProcBodyResult {
        proc: ProcDecl {
            decl_id: head.decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            name: head.name.clone(),
            definition_span: head.definition_span,
            note: head.note.clone(),
            params: head.params.clone(),
            comptime: head.comptime,
            return_type: head.return_type.clone(),
            body,
        },
        expr_facts: analyzer.expr_facts,
        diagnostics: analyzer.diagnostics,
    }
}

fn analyze_const_decl(
    item: &syntax::ConstSyntax,
    head: &ConstHead,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
) -> ConstAnalysisResult {
    let mut analyzer = Analyzer::default();
    let mut env = ScopeStack::new();
    let value = analyzer.analyze_expr(
        &item.value,
        struct_table,
        decl_table,
        heads,
        module_registry,
        head.container_id,
        head.decl_id,
        &mut env,
    );
    if value.const_value.is_none() && value.ty != Type::Unknown {
        analyzer.diagnostics.push(Diagnostic::error(
            format!("`{}` must be initialized with a comptime value", head.name),
            Some(item.name_span),
        ));
    }
    ConstAnalysisResult {
        decl: ConstDecl {
            decl_id: head.decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            name: head.name.clone(),
            definition_span: head.definition_span,
            note: head.note.clone(),
            ty: value.ty.clone(),
            value,
        },
        diagnostics: analyzer.diagnostics,
    }
}

pub fn collect_type_references(
    module: &syntax::ModuleSyntax,
    struct_table: &StructTable,
) -> Vec<TypeReference> {
    let heads = collect_decl_heads(module, &ModuleKey::SourcePath("<memory>".to_string()));
    let decl_table = collect_decl_table(&heads);
    let mut refs = Vec::new();
    collect_type_references_from_items(
        &module.items,
        struct_table,
        &decl_table,
        ContainerId(0),
        &mut refs,
    );
    refs
}

fn collect_type_references_from_items(
    items: &[syntax::ItemSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for item in items {
        match item {
            syntax::ItemSyntax::Directive(item) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &item.expr,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::ItemSyntax::Struct(item) => {
                let nested_container_id = decl_table
                    .resolve_member(current_container_id, &item.name)
                    .map(|decl| decl.container_id)
                    .unwrap_or(current_container_id);
                collect_type_references_from_struct_members(
                    &item.members,
                    struct_table,
                    decl_table,
                    nested_container_id,
                    refs,
                );
            }
            syntax::ItemSyntax::Tag(item) => {
                for variant in &item.variants {
                    if let Some(reference) = resolve_type_reference(
                        &variant.ty,
                        struct_table,
                        decl_table,
                        current_container_id,
                    ) {
                        refs.push(reference);
                    }
                }
            }
            syntax::ItemSyntax::Error(_) => {}
            syntax::ItemSyntax::Const(item) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &item.value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::ItemSyntax::Proc(item) => {
                for param in &item.params {
                    if let Some(reference) = resolve_type_reference(
                        &param.ty,
                        struct_table,
                        decl_table,
                        current_container_id,
                    ) {
                        refs.push(reference);
                    }
                }
                if let Some(return_type) = &item.return_type
                    && let Some(reference) = resolve_type_reference(
                        return_type,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                {
                    refs.push(reference);
                }
                collect_block_type_references(
                    &item.body,
                    struct_table,
                    decl_table,
                    current_container_id,
                    refs,
                );
            }
        }
    }
}

fn collect_type_references_from_struct_members(
    members: &[syntax::StructMemberSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for member in members {
        match member {
            syntax::StructMemberSyntax::Field(field) => {
                if let Some(reference) = resolve_type_reference(
                    &field.ty,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Directive(_)) => {}
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Struct(item)) => {
                let nested_container_id = decl_table
                    .resolve_member(current_container_id, &item.name)
                    .map(|decl| decl.container_id)
                    .unwrap_or(current_container_id);
                collect_type_references_from_struct_members(
                    &item.members,
                    struct_table,
                    decl_table,
                    nested_container_id,
                    refs,
                );
            }
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Tag(item)) => {
                for variant in &item.variants {
                    if let Some(reference) = resolve_type_reference(
                        &variant.ty,
                        struct_table,
                        decl_table,
                        current_container_id,
                    ) {
                        refs.push(reference);
                    }
                }
            }
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Error(_)) => {}
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Const(item)) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &item.value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Proc(item)) => {
                for param in &item.params {
                    if let Some(reference) = resolve_type_reference(
                        &param.ty,
                        struct_table,
                        decl_table,
                        current_container_id,
                    ) {
                        refs.push(reference);
                    }
                }
                if let Some(return_type) = &item.return_type
                    && let Some(reference) = resolve_type_reference(
                        return_type,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                {
                    refs.push(reference);
                }
                collect_block_type_references(
                    &item.body,
                    struct_table,
                    decl_table,
                    current_container_id,
                    refs,
                );
            }
        }
    }
}

impl Analyzer {
    fn contextualize_expr_type(&mut self, mut expr: Expr, expected: &Type) -> Expr {
        if expr.ty != Type::Unknown
            && expr.ty != *expected
            && let Some(wrapped) = wrap_expr_for_expected_type(&expr, expected)
        {
            expr = wrapped;
            if let Some(fact) = self
                .expr_facts
                .iter_mut()
                .rev()
                .find(|fact| fact.expr_id == expr.expr_id)
            {
                fact.ty = expr.ty.clone();
            }
            return expr;
        }
        if expr.ty != Type::Unknown
            && expr.ty != *expected
            && types_compatible_with_value(expected, &expr.ty, expr.const_value.as_ref())
        {
            expr.ty = expected.clone();
            if let Some(fact) = self
                .expr_facts
                .iter_mut()
                .rev()
                .find(|fact| fact.expr_id == expr.expr_id)
            {
                fact.ty = expr.ty.clone();
            }
        }
        expr
    }

    fn analyze_block(
        &mut self,
        block: &syntax::BlockSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Block {
        let mut statements = Vec::new();

        for statement in &block.statements {
            match statement {
                syntax::StmtSyntax::Binding(statement) => {
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let explicit_type = statement
                        .ty
                        .as_ref()
                        .map(|ty| {
                            lower_type_in_scope(
                                ty,
                                ctx.current_container_id,
                                ctx.heads,
                                ctx.decl_table,
                                ctx.module_registry,
                            )
                        })
                        .unwrap_or(Type::Unknown);
                    let binding_type = if explicit_type == Type::Unknown {
                        value.ty.clone()
                    } else {
                        explicit_type
                    };
                    let value = self.contextualize_expr_type(value, &binding_type);
                    if value.ty != Type::Unknown
                        && !types_compatible_with_value(
                            &binding_type,
                            &value.ty,
                            value.const_value.as_ref(),
                        )
                    {
                        let message = error_union_message(
                            &binding_type,
                            &value.ty,
                            nullable_to_nonnullable_message(
                                &binding_type,
                                &value.ty,
                                format!(
                                    "Binding `{}` expects `{}`. Found `{}` instead.",
                                    statement.name,
                                    binding_type.display(),
                                    value.ty.display()
                                ),
                            ),
                        );
                        self.diagnostics
                            .push(Diagnostic::error(message, Some(value.span)));
                    }
                    let binding = Binding {
                        name: statement.name.clone(),
                        definition_span: statement.name_span,
                        note: statement.note.clone(),
                        ty: binding_type.clone(),
                        mutable: statement.mutable,
                    };
                    env.insert(
                        binding.name.clone(),
                        BindingInfo {
                            ty: binding_type,
                            mutable: binding.mutable,
                            const_value: value.const_value.clone(),
                            definition_span: binding.definition_span,
                        },
                    );
                    statements.push(Stmt::Bind {
                        span: statement.name_span,
                        binding,
                        value,
                    });
                }
                syntax::StmtSyntax::Assign(statement) => {
                    let target = self.analyze_place(
                        &statement.target,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let value = self.contextualize_expr_type(value, &target.ty);
                    if target.ty != Type::Unknown
                        && value.ty != Type::Unknown
                        && !types_compatible_with_value(
                            &target.ty,
                            &value.ty,
                            value.const_value.as_ref(),
                        )
                    {
                        let message = error_union_message(
                            &target.ty,
                            &value.ty,
                            nullable_to_nonnullable_message(
                                &target.ty,
                                &value.ty,
                                format!(
                                    "Cannot assign `{}` to `{}`.",
                                    value.ty.display(),
                                    target.ty.display()
                                ),
                            ),
                        );
                        self.diagnostics
                            .push(Diagnostic::error(message, Some(value.span)));
                    }
                    self.diagnose_runtime_only_value_use(
                        &target.ty,
                        statement.target.root_span,
                        "assignment targets must be runtime-lowerable",
                        ctx,
                    );
                    self.diagnose_runtime_only_value_use(
                        &value.ty,
                        value.span,
                        "assigned values must be runtime-lowerable",
                        ctx,
                    );
                    statements.push(Stmt::Assign {
                        span: statement.target.root_span,
                        target,
                        value,
                    });
                }
                syntax::StmtSyntax::Match(statement) => {
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    self.diagnose_runtime_only_value_use(
                        &value.ty,
                        syntax_expr_span(&statement.value),
                        "`match` requires a runtime value",
                        ctx,
                    );
                    let mut arms = Vec::new();
                    let mut saw_wildcard = false;
                    let mut saw_true = false;
                    let mut saw_false = false;
                    let mut saw_option_none = false;
                    let mut saw_option_some = false;
                    let mut seen_tag_variants = HashSet::new();
                    for arm in &statement.arms {
                        let pattern = analyze_match_pattern(
                            &arm.pattern,
                            &value.ty,
                            ctx.struct_table,
                            &mut self.diagnostics,
                        );
                        match &pattern {
                            MatchPattern::Wildcard(span) => {
                                if saw_wildcard {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `_` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_wildcard = true;
                            }
                            MatchPattern::Bool(true, span) => {
                                if saw_true {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `true` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_true = true;
                            }
                            MatchPattern::Bool(false, span) => {
                                if saw_false {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `false` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_false = true;
                            }
                            MatchPattern::OptionNone(span) => {
                                if saw_option_none {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `None` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_option_none = true;
                            }
                            MatchPattern::OptionSome { span, .. } => {
                                if saw_option_some {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `Some(...)` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_option_some = true;
                            }
                            MatchPattern::TagVariant { name, span, .. } => {
                                if !seen_tag_variants.insert(name.clone()) {
                                    self.diagnostics.push(Diagnostic::error(
                                        format!("duplicate `.{name}` match arm"),
                                        Some(*span),
                                    ));
                                }
                            }
                            MatchPattern::Int(_, _) | MatchPattern::String(_, _) => {}
                        }
                        env.push_scope();
                        if let MatchPattern::OptionSome {
                            binding: Some(binding),
                            ..
                        } = &pattern
                        {
                            env.insert(
                                binding.name.clone(),
                                BindingInfo {
                                    ty: binding.ty.clone(),
                                    mutable: false,
                                    const_value: None,
                                    definition_span: binding.definition_span,
                                },
                            );
                        }
                        if let MatchPattern::TagVariant {
                            binding: Some(binding),
                            ..
                        } = &pattern
                        {
                            env.insert(
                                binding.name.clone(),
                                BindingInfo {
                                    ty: binding.ty.clone(),
                                    mutable: false,
                                    const_value: None,
                                    definition_span: binding.definition_span,
                                },
                            );
                        }
                        let block = self.analyze_block(&arm.block, ctx, env);
                        env.pop_scope();
                        arms.push(MatchArm { pattern, block });
                    }
                    if !patterns_cover_type(
                        &value.ty,
                        saw_wildcard,
                        saw_true,
                        saw_false,
                        saw_option_none,
                        saw_option_some,
                        &seen_tag_variants,
                        ctx.struct_table,
                    ) {
                        self.diagnostics.push(Diagnostic::error(
                            "match must include `_` or be exhaustive for `bool`, `?T`, `Error!T`, or `tag`",
                            Some(syntax_expr_span(&statement.value)),
                        ));
                    }
                    statements.push(Stmt::Match {
                        span: syntax_expr_span(&statement.value),
                        value,
                        arms,
                    });
                }
                syntax::StmtSyntax::For(statement) => {
                    let span = match &statement.source {
                        syntax::ForSourceSyntax::Expr(expr) => syntax_expr_span(expr),
                        syntax::ForSourceSyntax::Range { start, .. } => syntax_expr_span(start),
                    };
                    let (source, bindings) = match &statement.source {
                        syntax::ForSourceSyntax::Expr(expr) => {
                            let value = self.analyze_expr(
                                expr,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
                                ctx.current_proc_decl_id,
                                env,
                            );
                            self.diagnose_runtime_only_value_use(
                                &value.ty,
                                syntax_expr_span(expr),
                                "`for` requires a runtime source",
                                ctx,
                            );
                            let value_ty = value.ty.clone();
                            match value_ty {
                                Type::Slice { element, .. } => {
                                    let element_ty = (*element).clone();
                                    let bindings = match statement.bindings.as_slice() {
                                        [item] => vec![Binding {
                                            name: item.name.clone(),
                                            definition_span: item.span,
                                            note: None,
                                            ty: element_ty.clone(),
                                            mutable: false,
                                        }],
                                        [index, item] => vec![
                                            Binding {
                                                name: index.name.clone(),
                                                definition_span: index.span,
                                                note: None,
                                                ty: Type::U64,
                                                mutable: false,
                                            },
                                            Binding {
                                                name: item.name.clone(),
                                                definition_span: item.span,
                                                note: None,
                                                ty: element_ty.clone(),
                                                mutable: false,
                                            },
                                        ],
                                        _ => {
                                            self.diagnostics.push(Diagnostic::error(
                                                "slice `for` expects `|item|` or `|index, item|`",
                                                Some(span),
                                            ));
                                            Vec::new()
                                        }
                                    };
                                    (ForSource::Slice { value, element_ty }, bindings)
                                }
                                Type::Unknown => (
                                    ForSource::Slice {
                                        value,
                                        element_ty: Type::Unknown,
                                    },
                                    Vec::new(),
                                ),
                                other => {
                                    self.diagnostics.push(Diagnostic::error(
                                        format!(
                                            "`for` only accepts slices or ranges, got `{}`",
                                            other.display()
                                        ),
                                        Some(span),
                                    ));
                                    (
                                        ForSource::Slice {
                                            value,
                                            element_ty: Type::Unknown,
                                        },
                                        Vec::new(),
                                    )
                                }
                            }
                        }
                        syntax::ForSourceSyntax::Range {
                            start,
                            end,
                            inclusive,
                        } => {
                            let start = self.analyze_expr(
                                start,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
                                ctx.current_proc_decl_id,
                                env,
                            );
                            let end = self.analyze_expr(
                                end,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
                                ctx.current_proc_decl_id,
                                env,
                            );
                            self.diagnose_runtime_only_value_use(
                                &start.ty,
                                start.span,
                                "`for` range start must be runtime-lowerable",
                                ctx,
                            );
                            self.diagnose_runtime_only_value_use(
                                &end.ty,
                                end.span,
                                "`for` range end must be runtime-lowerable",
                                ctx,
                            );
                            let range_ty =
                                resolve_for_range_type(&start, &end, &mut self.diagnostics, span);
                            if statement.bindings.len() != 1 {
                                self.diagnostics.push(Diagnostic::error(
                                    "range `for` expects exactly one binding",
                                    Some(span),
                                ));
                            }
                            let bindings = statement
                                .bindings
                                .first()
                                .map(|binding| {
                                    vec![Binding {
                                        name: binding.name.clone(),
                                        definition_span: binding.span,
                                        note: None,
                                        ty: range_ty.clone(),
                                        mutable: false,
                                    }]
                                })
                                .unwrap_or_default();
                            (
                                ForSource::Range {
                                    start,
                                    end,
                                    inclusive: *inclusive,
                                    ty: range_ty,
                                },
                                bindings,
                            )
                        }
                    };

                    env.push_scope();
                    for binding in &bindings {
                        env.insert(
                            binding.name.clone(),
                            BindingInfo {
                                ty: binding.ty.clone(),
                                mutable: false,
                                const_value: None,
                                definition_span: binding.definition_span,
                            },
                        );
                    }
                    let body = self.analyze_block(&statement.body, ctx, env);
                    env.pop_scope();

                    statements.push(Stmt::For(ForStmt {
                        span,
                        source,
                        bindings,
                        body,
                    }));
                }
                syntax::StmtSyntax::While(statement) => {
                    let condition = self.analyze_expr(
                        &statement.condition,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    self.diagnose_runtime_only_value_use(
                        &condition.ty,
                        syntax_expr_span(&statement.condition),
                        "`while` requires a runtime condition",
                        ctx,
                    );
                    if condition.ty != Type::Bool && condition.ty != Type::Unknown {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "`while` condition must be `bool`, got `{}`",
                                condition.ty.display()
                            ),
                            Some(syntax_expr_span(&statement.condition)),
                        ));
                    }
                    env.push_scope();
                    let body = self.analyze_block(&statement.body, ctx, env);
                    env.pop_scope();
                    statements.push(Stmt::While(WhileStmt {
                        span: syntax_expr_span(&statement.condition),
                        condition,
                        body,
                    }));
                }
                syntax::StmtSyntax::Give(expr) => {
                    let expr = self.analyze_expr(
                        expr,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let Some(give_type) = ctx.give_type else {
                        self.diagnostics.push(Diagnostic::error(
                            "`give` is only valid inside `catch` blocks",
                            Some(expr.span),
                        ));
                        statements.push(Stmt::Expr(expr));
                        continue;
                    };
                    let expr = self.contextualize_expr_type(expr, give_type);
                    if expr.ty != Type::Unknown
                        && !types_compatible_with_value(
                            give_type,
                            &expr.ty,
                            expr.const_value.as_ref(),
                        )
                    {
                        self.diagnostics.push(Diagnostic::error(
                            error_union_message(
                                give_type,
                                &expr.ty,
                                format!(
                                    "`give` expects `{}`. Found `{}` instead.",
                                    give_type.display(),
                                    expr.ty.display()
                                ),
                            ),
                            Some(expr.span),
                        ));
                    }
                    statements.push(Stmt::Give {
                        span: expr.span,
                        value: expr,
                    });
                }
                syntax::StmtSyntax::Return(expr) => {
                    let expr = expr.as_ref().map(|expr| {
                        let expr = self.analyze_expr(
                            expr,
                            ctx.struct_table,
                            ctx.decl_table,
                            ctx.heads,
                            ctx.module_registry,
                            ctx.current_container_id,
                            ctx.current_proc_decl_id,
                            env,
                        );
                        self.contextualize_expr_type(expr, ctx.return_type)
                    });
                    let actual = expr
                        .as_ref()
                        .map(|expr| expr.ty.clone())
                        .unwrap_or(Type::Unit);
                    if actual != Type::Unknown
                        && !types_compatible_with_value(
                            ctx.return_type,
                            &actual,
                            expr.as_ref().and_then(|expr| expr.const_value.as_ref()),
                        )
                    {
                        let message = error_union_message(
                            ctx.return_type,
                            &actual,
                            nullable_to_nonnullable_message(
                                ctx.return_type,
                                &actual,
                                format!(
                                    "Return type mismatch. Expected `{}`. Found `{}` instead.",
                                    ctx.return_type.display(),
                                    actual.display()
                                ),
                            ),
                        );
                        self.diagnostics.push(Diagnostic::error(
                            message,
                            expr.as_ref().map(|expr| expr.span),
                        ));
                    }
                    if let Some(expr) = expr.as_ref() {
                        if type_contains_allocator(&expr.ty, AllocatorKind::Stack) {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "cannot return `{}`-allocated reference values",
                                    AllocatorKind::Stack.display()
                                ),
                                Some(expr.span),
                            ));
                        }
                        self.diagnose_runtime_only_value_use(
                            &expr.ty,
                            expr.span,
                            "returned values must be runtime-lowerable",
                            ctx,
                        );
                    }
                    statements.push(Stmt::Return {
                        span: expr.as_ref().map(|expr| expr.span),
                        value: expr,
                    });
                }
                syntax::StmtSyntax::Expr(expr) => {
                    let expr = self.analyze_expr(
                        expr,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    if matches!(expr.ty, Type::ErrorUnion { .. }) {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "unhandled `{}`; use `try`, `catch`, or `match`",
                                expr.ty.display()
                            ),
                            Some(expr.span),
                        ));
                    }
                    self.diagnose_runtime_only_value_use(
                        &expr.ty,
                        expr.span,
                        "expression statements must be runtime-lowerable",
                        ctx,
                    );
                    statements.push(Stmt::Expr(expr));
                }
            }
        }

        Block { statements }
    }

    fn analyze_place(
        &mut self,
        place: &syntax::PlaceSyntax,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Place {
        let Some(binding) = env.get(&place.root) else {
            self.diagnostics.push(Diagnostic::error(
                format!("unknown binding `{}`", place.root),
                None,
            ));
            return Place {
                root: place.root.clone(),
                projections: place
                    .projections
                    .iter()
                    .map(|projection| match projection {
                        syntax::PlaceProjectionSyntax::Deref(_) => PlaceProjection::Deref,
                        syntax::PlaceProjectionSyntax::Field(field, _) => {
                            PlaceProjection::Field(field.clone())
                        }
                        syntax::PlaceProjectionSyntax::Index(index, _) => PlaceProjection::Index(
                            self.analyze_expr(
                                index,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            ),
                        ),
                    })
                    .collect(),
                ty: Type::Unknown,
            };
        };

        let mut current = binding.ty.clone();
        let mut can_assign = binding.mutable;
        let mut analyzed_projections = Vec::with_capacity(place.projections.len());
        for projection in &place.projections {
            match projection {
                syntax::PlaceProjectionSyntax::Deref(_) => {
                    match current.clone() {
                        Type::Pointer {
                            pointee, mutable, ..
                        } => {
                            current = pointee.as_ref().clone();
                            can_assign = mutable;
                        }
                        Type::Option(inner) => {
                            let message = if matches!(inner.as_ref(), Type::Pointer { .. }) {
                                "cannot dereference nullable pointer; handle `?T` with `match` first"
                            } else {
                                "cannot dereference nullable value; handle `?T` with `match` first"
                            };
                            self.diagnostics.push(Diagnostic::error(message, None));
                            current = Type::Unknown;
                        }
                        Type::Unknown => current = Type::Unknown,
                        other => {
                            self.diagnostics.push(Diagnostic::error(
                                format!("cannot dereference non-pointer type `{}`", other.display()),
                                None,
                            ));
                            current = Type::Unknown;
                        }
                    }
                    analyzed_projections.push(PlaceProjection::Deref);
                }
                syntax::PlaceProjectionSyntax::Field(field, _) => {
                    can_assign =
                        can_assign && lookup_field_decl(&current, field, struct_table).is_some();
                    current =
                        lookup_field_type(&current, field, struct_table, &mut self.diagnostics);
                    analyzed_projections.push(PlaceProjection::Field(field.clone()));
                }
                syntax::PlaceProjectionSyntax::Index(index, _) => {
                    let index = self.analyze_expr(
                        index,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    );
                    if !gc_length_argument_valid(&index) {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "slice index must be an integer, found `{}`",
                                index.ty.display()
                            ),
                            Some(index.span),
                        ));
                        current = Type::Unknown;
                    } else {
                        current = match current.clone() {
                            Type::Slice { element, .. } => {
                                can_assign = true;
                                element.as_ref().clone()
                            }
                            Type::Unknown => Type::Unknown,
                            other => {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "cannot index non-slice type `{}` in assignment target",
                                        other.display()
                                    ),
                                    Some(index.span),
                                ));
                                Type::Unknown
                            }
                        };
                    }
                    analyzed_projections.push(PlaceProjection::Index(index));
                }
            }
        }

        if !can_assign {
            self.diagnostics.push(Diagnostic::error(
                format!(
                    "cannot assign through `{}` because the place is not mutable",
                    place.root
                ),
                None,
            ));
        }

        Place {
            root: place.root.clone(),
            projections: analyzed_projections,
            ty: current,
        }
    }

    fn analyze_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Expr {
        let expr_id = self.alloc_expr_id();
        let expr = match expr {
            syntax::ExprSyntax::Int(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::Int(*value),
                ty: Type::ConstInt,
                const_value: Some(Value::Int(*value)),
                resolved_to: None,
            },
            syntax::ExprSyntax::Bool(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::Bool(*value),
                ty: Type::Bool,
                const_value: Some(Value::Bool(*value)),
                resolved_to: None,
            },
            syntax::ExprSyntax::String(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::String(value.clone()),
                ty: Type::String,
                const_value: Some(Value::String(value.clone())),
                resolved_to: None,
            },
            syntax::ExprSyntax::StructType(members, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::StructTypeLiteral(
                    members
                        .iter()
                        .filter_map(|member| match member {
                            syntax::StructMemberSyntax::Field(field) => Some({
                            let ty = lower_type_in_scope(
                                &field.ty,
                                current_container_id,
                                heads,
                                decl_table,
                                module_registry,
                            );
                            FieldDecl {
                                name: field.name.clone(),
                                definition_span: field.name_span,
                                mutable: field.mutable,
                                ty,
                            }
                            }),
                            syntax::StructMemberSyntax::Item(_) => None,
                        })
                        .collect(),
                ),
                ty: Type::Type,
                const_value: None,
                resolved_to: None,
            },
            syntax::ExprSyntax::StructValue(ty, fields, span) => {
                let struct_ty = lower_type_in_scope(
                    ty,
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                );
                let struct_display = struct_ty.display();
                let struct_info = match &struct_ty {
                    Type::Aggregate(aggregate) => struct_table.get_aggregate(aggregate).cloned(),
                    Type::Unknown => None,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "struct value literals require a struct type, got `{}`",
                                other.display()
                            ),
                            Some(*span),
                        ));
                        None
                    }
                };
                if let Type::Aggregate(aggregate) = &struct_ty
                    && struct_info.is_none()
                {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown struct type `{}`", aggregate.name),
                        Some(*span),
                    ));
                }
                if matches!(
                    struct_info.as_ref().map(|info| info.kind),
                    Some(AggregateKind::Tag)
                ) {
                    self.diagnostics.push(Diagnostic::error(
                        "tag value construction requires `Type.variant{value}`, not a struct literal",
                        Some(*span),
                    ));
                }

                let mut seen_fields = HashSet::new();
                let mut analyzed_fields = Vec::new();
                for field in fields {
                    let value = self.analyze_expr(
                        &field.value,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    );
                    let value = match struct_info
                        .as_ref()
                        .and_then(|info| info.fields.get(&field.name))
                    {
                        Some(expected_field) => {
                            self.contextualize_expr_type(value, &expected_field.ty)
                        }
                        None => value,
                    };
                    if !seen_fields.insert(field.name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            format!("duplicate field `{}` in struct value literal", field.name),
                            Some(field.name_span),
                        ));
                    }
                    if let Some(info) = &struct_info {
                        match info.fields.get(&field.name) {
                            Some(expected_field)
                                if value.ty != Type::Unknown
                                    && !types_compatible_with_value(
                                        &expected_field.ty,
                                        &value.ty,
                                        value.const_value.as_ref(),
                                    ) =>
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "field `{}` expects `{}` but got `{}`",
                                        field.name,
                                        expected_field.ty.display(),
                                        value.ty.display()
                                    ),
                                    Some(field.name_span),
                                ));
                            }
                            None => self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "struct `{}` has no field `{}`",
                                    struct_display, field.name
                                ),
                                Some(field.name_span),
                            )),
                            _ => {}
                        }
                    }
                    analyzed_fields.push(FieldValueExpr {
                        name: field.name.clone(),
                        definition_span: field.name_span,
                        value,
                    });
                }
                if let Some(info) = &struct_info {
                    for field_name in info.fields.keys() {
                        if !seen_fields.contains(field_name) {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "struct value literal for `{}` is missing field `{}`",
                                    struct_display, field_name
                                ),
                                Some(*span),
                            ));
                        }
                    }
                }
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::StructValueLiteral(analyzed_fields),
                    ty: struct_ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Neg(expr, span) => {
                let inner = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let (ty, const_value) = match inner.const_value {
                    Some(Value::Int(value)) => (Type::ConstInt, Some(Value::Int(-value))),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "unary `-` currently requires an integer constant operand",
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Int(match const_value {
                        Some(Value::Int(value)) => value,
                        _ => 0,
                    }),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Not(expr, span) => {
                let inner = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let (ty, const_value) = match inner.const_value {
                    Some(Value::Bool(value)) => (Type::Bool, Some(Value::Bool(!value))),
                    _ if inner.ty == Type::Bool || inner.ty == Type::Unknown => (Type::Bool, None),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "logical `not` requires `bool`, got `{}`",
                                inner.ty.display()
                            ),
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Not(Box::new(inner)),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Name(name) => {
                if name.name == "None"
                    && env.get("None").is_none()
                    && decl_table
                        .resolve_in_scope(current_container_id, "None")
                        .is_none()
                {
                    return self.finish_expr(Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Option(Arc::new(Type::Unknown)),
                        const_value: Some(Value::OptionNone),
                        resolved_to: None,
                    });
                }
                let (ty, const_value, resolved_to) = env
                    .get(&name.name)
                    .map(|binding| {
                        (
                            binding.ty.clone(),
                            binding.const_value.clone(),
                            Some(Arc::new(ResolvedName {
                                name: name.name.clone(),
                                definition_module: heads
                                    .first()
                                    .map(|head| head.canonical_module_key())
                                    .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string())),
                                definition_span: binding.definition_span,
                                kind: ResolvedKind::Local,
                                canonical_path: None,
                            })),
                        )
                    })
                    .unwrap_or_else(|| {
                        decl_table
                            .resolve_in_scope(current_container_id, &name.name)
                            .map(|decl| {
                                (
                                    decl.ty.clone(),
                                    decl.const_value.clone(),
                                    Some(Arc::new(ResolvedName {
                                        name: name.name.clone(),
                                        definition_module: decl.canonical_path.module.clone(),
                                        definition_span: decl.definition_span,
                                        kind: ResolvedKind::Decl,
                                        canonical_path: Some(decl.canonical_path.clone()),
                                    })),
                                )
                            })
                            .unwrap_or_else(|| {
                                self.diagnostics.push(Diagnostic::error(
                                    format!("unknown binding `{}`", name.name),
                                    None,
                                ));
                                (Type::Unknown, None, None)
                            })
                    });
                Expr {
                    expr_id,
                    span: name.span,
                    kind: ExprKind::Name(name.name.clone()),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::InferredMember(name) => {
                if let Some(allocator) = allocator_kind_for_member(&name.name) {
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::Allocator,
                        const_value: Some(Value::Allocator(allocator)),
                        resolved_to: None,
                    }
                } else if let Some(abi) = abi_kind_for_member(&name.name) {
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::Abi,
                        const_value: Some(Value::Abi(abi)),
                        resolved_to: None,
                    }
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown inferred member `.{}`", name.name),
                        Some(name.span),
                    ));
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::InferredMember(name.name.clone()),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    }
                }
            }
            syntax::ExprSyntax::Type(ty) => Expr {
                expr_id,
                span: syntax_expr_span(&syntax::ExprSyntax::Type(ty.clone())),
                kind: ExprKind::Builtin("__type_expr".to_string()),
                ty: Type::Type,
                const_value: Some(Value::Type(lower_type_in_scope(
                    ty,
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                ))),
                resolved_to: None,
            },
            syntax::ExprSyntax::Builtin(name) => Expr {
                expr_id,
                span: name.span,
                kind: ExprKind::Builtin(name.name.clone()),
                ty: Type::Unknown,
                const_value: Some(Value::Builtin(name.name.clone())),
                resolved_to: None,
            },
            syntax::ExprSyntax::AddressOf(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if !expr_is_place(&inner) {
                    self.diagnostics.push(Diagnostic::error(
                        "cannot take the address of a non-place expression",
                        Some(*span),
                    ));
                    return Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Int(0),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    };
                }
                let mutable = expr_place_is_mutable(&inner, struct_table, env);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::AddressOf(Box::new(inner.clone())),
                    ty: Type::Pointer {
                        pointee: Arc::new(inner.ty.clone()),
                        mutable,
                        gc_managed: false,
                        allocator: None,
                    },
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Deref(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let ty = match &inner.ty {
                    Type::Pointer { pointee, .. } => pointee.as_ref().clone(),
                    Type::Option(option_inner) => {
                        let message = if matches!(option_inner.as_ref(), Type::Pointer { .. }) {
                            "cannot dereference nullable pointer; handle `?T` with `match` first"
                        } else {
                            "cannot dereference nullable value; handle `?T` with `match` first"
                        };
                        self.diagnostics
                            .push(Diagnostic::error(message, Some(*span)));
                        Type::Unknown
                    }
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot dereference non-pointer type `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Deref(Box::new(inner)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Field(base, field) => {
                let base = self.analyze_expr(
                    base,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if let Type::Aggregate(tag) = &base.ty
                    && let Some(tag_info) = struct_table.get_aggregate(tag)
                    && matches!(tag_info.kind, AggregateKind::Tag)
                    && let Some(variant_field) = tag_info.fields.get(&field.name)
                    && matches!(variant_field.ty, Type::Unit)
                {
                    return self.finish_expr(Expr {
                        expr_id,
                        span: field.span,
                        kind: ExprKind::TagValueLiteral {
                            tag_name: tag.name.clone(),
                            variant_name: field.name.clone(),
                            value: None,
                        },
                        ty: Type::Aggregate(tag.clone()),
                        const_value: None,
                        resolved_to: None,
                    });
                }
                let (ty, const_value, resolved_to) =
                    if let Some(Value::Type(Type::Module(path))) = base.const_value.as_ref() {
                        if path.module == current_module_key(heads) {
                            resolve_current_module_member(
                                &field.name,
                                field.span,
                                decl_table,
                                &mut self.diagnostics,
                            )
                        } else {
                            resolve_container_member(
                                &base,
                                &field.name,
                                field.span,
                                &current_module_key(heads),
                                decl_table,
                                module_registry,
                                &mut self.diagnostics,
                            )
                        }
                    } else if can_resolve_container_member(&base) {
                        resolve_container_member(
                            &base,
                            &field.name,
                            field.span,
                            &current_module_key(heads),
                            decl_table,
                            module_registry,
                            &mut self.diagnostics,
                        )
                    } else {
                        (
                            lookup_field_type(
                                &base.ty,
                                &field.name,
                                struct_table,
                                &mut self.diagnostics,
                            ),
                            None,
                            None,
                        )
                    };
                Expr {
                    expr_id,
                    span: field.span,
                    kind: ExprKind::Field(Box::new(base), field.name.clone()),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Index(base, index, span) => {
                let base = self.analyze_expr(
                    base,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let index = self.analyze_expr(
                    index,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if !gc_length_argument_valid(&index) {
                    self.diagnostics.push(Diagnostic::error(
                        format!(
                            "slice index expects an integer value, got `{}`",
                            index.ty.display()
                        ),
                        Some(index.span),
                    ));
                }
                let ty = match &base.ty {
                    Type::Slice { element, .. } => element.as_ref().clone(),
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot index non-slice type `{}`", other.display()),
                            Some(base.span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::SliceIndex(Box::new(base), Box::new(index)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::TagValue(callee, value, span) => {
                let syntax::ExprSyntax::Field(base_syntax, field_name) = callee.as_ref() else {
                    self.diagnostics.push(Diagnostic::error(
                        "tag construction requires `Type.variant{value}`",
                        Some(*span),
                    ));
                    return self.finish_expr(Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    });
                };
                let base = self.analyze_expr(
                    base_syntax,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if let Type::Aggregate(tag) = &base.ty
                    && let Some(tag_info) = struct_table.get_aggregate(tag)
                    && matches!(tag_info.kind, AggregateKind::Tag)
                {
                    let Some(variant_field) = tag_info.fields.get(&field_name.name) else {
                        self.diagnostics.push(Diagnostic::error(
                            format!("tag `{}` has no variant `{}`", tag.name, field_name.name),
                            Some(*span),
                        ));
                        return self.finish_expr(Expr {
                            expr_id,
                            span: *span,
                            kind: ExprKind::OptionNone,
                            ty: Type::Unknown,
                            const_value: None,
                            resolved_to: None,
                        });
                    };
                    let value = match value {
                        Some(value) => {
                            let value = self.analyze_expr(
                                value,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            );
                            let value = self.contextualize_expr_type(value, &variant_field.ty);
                            if matches!(variant_field.ty, Type::Unit) {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "tag variant `{}.{}` has no payload; use `{}.{}`{{}}",
                                        tag.name, field_name.name, tag.name, field_name.name
                                    ),
                                    Some(*span),
                                ));
                            } else if value.ty != Type::Unknown
                                && !types_compatible_with_value(
                                    &variant_field.ty,
                                    &value.ty,
                                    value.const_value.as_ref(),
                                )
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "tag variant `{}.{}` expects `{}` but got `{}`",
                                        tag.name,
                                        field_name.name,
                                        variant_field.ty.display(),
                                        value.ty.display()
                                    ),
                                    Some(*span),
                                ));
                            }
                            Some(Box::new(value))
                        }
                        None => {
                            if !matches!(variant_field.ty, Type::Unit) {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "tag variant `{}.{}` expects `{}`; provide a payload",
                                        tag.name,
                                        field_name.name,
                                        variant_field.ty.display()
                                    ),
                                    Some(*span),
                                ));
                            }
                            None
                        }
                    };
                    return self.finish_expr(Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::TagValueLiteral {
                            tag_name: tag.name.clone(),
                            variant_name: field_name.name.clone(),
                            value,
                        },
                        ty: Type::Aggregate(tag.clone()),
                        const_value: None,
                        resolved_to: None,
                    });
                }
                self.diagnostics.push(Diagnostic::error(
                    "tag construction requires `Type.variant{value}`",
                    Some(*span),
                ));
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::OptionNone,
                    ty: Type::Unknown,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Call(callee, args) => {
                if let syntax::ExprSyntax::Name(name) = callee.as_ref()
                    && name.name == "Some"
                    && env.get("Some").is_none()
                    && decl_table
                        .resolve_in_scope(current_container_id, "Some")
                        .is_none()
                {
                    let args = args
                        .iter()
                        .map(|arg| {
                            self.analyze_expr(
                                arg,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            )
                        })
                        .collect::<Vec<_>>();
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "`Some(...)` expects exactly one argument",
                            Some(name.span),
                        ));
                        return self.finish_expr(Expr {
                            expr_id,
                            span: name.span,
                            kind: ExprKind::OptionNone,
                            ty: Type::Unknown,
                            const_value: None,
                            resolved_to: None,
                        });
                    }
                    let value = args.into_iter().next().expect("checked arg length");
                    let const_value = value
                        .const_value
                        .as_ref()
                        .map(|value| Value::OptionSome(Box::new(value.clone())));
                    return self.finish_expr(Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::OptionSome(Box::new(value.clone())),
                        ty: Type::Option(Arc::new(value.ty.clone())),
                        const_value,
                        resolved_to: None,
                    });
                }
                if let syntax::ExprSyntax::Field(base_syntax, member_name) = callee.as_ref() {
                    if let Some(expr) = self.analyze_method_call(
                        expr_id,
                        base_syntax,
                        member_name,
                        args,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    ) {
                        return self.finish_expr(expr);
                    }
                    if let Some(expr) = self.analyze_container_member_call(
                        expr_id,
                        base_syntax,
                        member_name,
                        args,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    ) {
                        return self.finish_expr(expr);
                    }
                }
                let callee = self.analyze_expr(
                    callee,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let called_proc =
                    find_called_proc_head(&callee, heads, module_registry, &current_module_key(heads));
                let args = args
                    .iter()
                    .enumerate()
                    .map(|(index, arg)| {
                        if ((index == 1
                                && matches!(
                                    &callee.kind,
                                    ExprKind::Builtin(name) if name == "create" || name == "alloc"
                                ))
                            || (index == 2
                                && matches!(
                                    &callee.kind,
                                    ExprKind::Builtin(name) if name == "extern"
                                )))
                            && let Some(type_expr) = self.analyze_type_argument_expr(
                                arg,
                                current_container_id,
                                heads,
                                decl_table,
                                module_registry,
                            )
                        {
                            type_expr
                        } else if matches!(
                            called_proc.and_then(|proc| proc.params.get(index)),
                            Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
                        ) && let Some(type_expr) = self.analyze_type_argument_expr(
                            arg,
                            current_container_id,
                            heads,
                            decl_table,
                            module_registry,
                        ) {
                            type_expr
                        } else {
                            self.analyze_expr(
                                arg,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            )
                        }
                    })
                    .collect::<Vec<_>>();
                let mut args = args;
                if let Some(proc) = called_proc {
                    for (arg, param) in args.iter_mut().zip(&proc.params) {
                        let expr = std::mem::replace(
                            arg,
                            Expr {
                                expr_id,
                                span: arg.span,
                                kind: ExprKind::OptionNone,
                                ty: Type::Unknown,
                                const_value: None,
                                resolved_to: None,
                            },
                        );
                        *arg = self.contextualize_expr_type(expr, &param.binding.ty);
                    }
                } else if let Some(Type::Proc { params, .. }) = extern_proc_type(&callee) {
                    for (arg, param) in args.iter_mut().zip(params) {
                        let expr = std::mem::replace(
                            arg,
                            Expr {
                                expr_id,
                                span: arg.span,
                                kind: ExprKind::OptionNone,
                                ty: Type::Unknown,
                                const_value: None,
                                resolved_to: None,
                            },
                        );
                        *arg = self.contextualize_expr_type(expr, &param.ty);
                    }
                }
                let (ty, const_value, resolved_to) = evaluate_builtin_call(
                    &callee,
                    &args,
                    &current_module_key(heads),
                    current_container_id,
                    heads,
                    module_registry,
                    &mut self.diagnostics,
                );
                let (ty, resolved_to) = if ty == Type::Unknown && const_value.is_none() {
                    resolve_direct_call(
                        &callee,
                        &args,
                        heads,
                        module_registry,
                        &current_module_key(heads),
                        &mut self.diagnostics,
                    )
                    .unwrap_or((ty, resolved_to))
                } else {
                    (ty, resolved_to)
                };
                Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Try(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let ty = match &inner.ty {
                    Type::ErrorUnion { error, payload } => {
                        match current_proc_error_type(current_proc_decl_id, heads) {
                            Some(return_error)
                                if types_compatible_with_value(return_error, error, None) =>
                            {
                                payload.as_ref().clone()
                            }
                            Some(return_error) => {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "`try` cannot return `{}` from a proc returning `{}`",
                                        error.display(),
                                        return_error.display()
                                    ),
                                    Some(*span),
                                ));
                                Type::Unknown
                            }
                            None => {
                                self.diagnostics.push(Diagnostic::error(
                                    "`try` requires the current proc to return `Error!T`"
                                        .to_string(),
                                    Some(*span),
                                ));
                                Type::Unknown
                            }
                        }
                    }
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("`try` requires `Error!T`, got `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Try(Box::new(inner)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::OrElse(inner, fallback, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let option_inner_ty = match &inner.ty {
                    Type::Option(option_inner) => option_inner.as_ref().clone(),
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("`orelse` requires `?T`, got `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                let fallback = self.analyze_expr(
                    fallback,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let fallback = self.contextualize_expr_type(fallback, &option_inner_ty);
                if option_inner_ty != Type::Unknown
                    && fallback.ty != Type::Unknown
                    && !types_compatible_with_value(
                        &option_inner_ty,
                        &fallback.ty,
                        fallback.const_value.as_ref(),
                    )
                {
                    self.diagnostics.push(Diagnostic::error(
                        nullable_to_nonnullable_message(
                            &option_inner_ty,
                            &fallback.ty,
                            format!(
                                "`orelse` fallback expects `{}`. Found `{}` instead.",
                                option_inner_ty.display(),
                                fallback.ty.display()
                            ),
                        ),
                        Some(fallback.span),
                    ));
                }
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::OrElse(Box::new(inner), Box::new(fallback)),
                    ty: option_inner_ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding,
                block,
                span,
            } => {
                let expr = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let (error_ty, payload_ty) = match &expr.ty {
                    Type::ErrorUnion { error, payload } => {
                        (error.as_ref().clone(), payload.as_ref().clone())
                    }
                    Type::Unknown => (Type::Unknown, Type::Unknown),
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("`catch` requires `Error!T`, got `{}`", other.display()),
                            Some(*span),
                        ));
                        (Type::Unknown, Type::Unknown)
                    }
                };
                let mut catch_env = ScopeStack {
                    scopes: env.scopes.clone(),
                };
                catch_env.push_scope();
                let binding = match binding {
                    Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) => None,
                    Some(syntax::OptionPatternBindingSyntax::Name(name, binding_span)) => {
                        let binding = Binding {
                            name: name.clone(),
                            definition_span: *binding_span,
                            note: None,
                            ty: error_ty.clone(),
                            mutable: false,
                        };
                        catch_env.insert(
                            binding.name.clone(),
                            BindingInfo {
                                ty: binding.ty.clone(),
                                mutable: false,
                                const_value: None,
                                definition_span: binding.definition_span,
                            },
                        );
                        Some(binding)
                    }
                    None => None,
                };
                let block = self.analyze_block(
                    block,
                    &BodyAnalysisCtx {
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        return_type: current_proc_return_type(current_proc_decl_id, heads),
                        give_type: Some(&payload_ty),
                        current_container_id,
                        current_proc_decl_id,
                        runtime_lowerable: current_proc_is_runtime_lowerable(
                            current_proc_decl_id,
                            heads,
                        ),
                    },
                    &mut catch_env,
                );
                if !block_guarantees_give_or_return(&block, struct_table) {
                    self.diagnostics.push(Diagnostic::error(
                        "`catch` block must end every path with `give` or `return`",
                        Some(*span),
                    ));
                }
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Catch {
                        expr: Box::new(expr),
                        binding,
                        block,
                    },
                    ty: payload_ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Binary(lhs, op, rhs, span) => {
                let lhs = self.analyze_expr(
                    lhs,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                let rhs = self.analyze_expr(
                    rhs,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                );
                if let Some(op) = lower_compare_op(*op) {
                    let (ty, const_value) =
                        analyze_compare_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                    Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Compare(Box::new(lhs), op, Box::new(rhs)),
                        ty,
                        const_value,
                        resolved_to: None,
                    }
                } else {
                    let op = lower_binary_op(*op).expect("non-compare binary op");
                    let (ty, const_value) =
                        analyze_binary_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                    Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Binary(Box::new(lhs), op, Box::new(rhs)),
                        ty,
                        const_value,
                        resolved_to: None,
                    }
                }
            }
        };
        self.finish_expr(expr)
    }

    #[allow(clippy::too_many_arguments)]
    fn analyze_method_call(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let base = self.analyze_expr(
            base_syntax,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        );
        let (proc, resolved_to) = find_method_proc_head(
            &base,
            &member_name.name,
            &current_module_key(heads),
            decl_table,
            module_registry,
            heads,
        )?;
        let first_param = proc.params.first()?;
        let receiver = self.method_receiver_expr(
            expr_id,
            base_syntax,
            &base,
            &first_param.binding.ty,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        )?;

        if proc.params.len() != arg_syntaxes.len() + 1 {
            self.diagnostics.push(Diagnostic::error(
                format!(
                    "method `{}` expects {} arguments but got {}",
                    proc.name,
                    proc.params.len() - 1,
                    arg_syntaxes.len()
                ),
                Some(member_name.span),
            ));
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(
                    Box::new(Expr {
                        expr_id,
                        span: member_name.span,
                        kind: ExprKind::Name(member_name.name.clone()),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: Some(resolved_to.clone()),
                    }),
                    vec![receiver],
                ),
                ty: proc.return_type.clone(),
                const_value: None,
                resolved_to: Some(resolved_to),
            });
        }

        let mut args = Vec::with_capacity(arg_syntaxes.len() + 1);
        args.push(receiver);
        for (arg_syntax, param) in arg_syntaxes.iter().zip(proc.params.iter().skip(1)) {
            let arg = self.analyze_expr(
                arg_syntax,
                struct_table,
                decl_table,
                heads,
                module_registry,
                current_container_id,
                current_proc_decl_id,
                env,
            );
            args.push(self.contextualize_expr_type(arg, &param.binding.ty));
        }

        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Name(member_name.name.clone()),
            ty: Type::Unknown,
            const_value: None,
            resolved_to: Some(resolved_to.clone()),
        };
        Some(Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty: proc.return_type.clone(),
            const_value: None,
            resolved_to: Some(resolved_to),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn analyze_container_member_call(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let analyzed_base = self.analyze_expr(
            base_syntax,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        );
        let base = if can_resolve_container_member(&analyzed_base) {
            analyzed_base
        } else {
            self.analyze_type_argument_expr(
                base_syntax,
                current_container_id,
                heads,
                decl_table,
                module_registry,
            )?
        };
        if !can_resolve_container_member(&base) {
            return None;
        }

        let (ty, const_value, resolved_to) = resolve_container_member(
            &base,
            &member_name.name,
            member_name.span,
            &current_module_key(heads),
            decl_table,
            module_registry,
            &mut self.diagnostics,
        );
        if matches!(ty, Type::Unknown) && const_value.is_none() && resolved_to.is_none() {
            return None;
        }

        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Field(Box::new(base), member_name.name.clone()),
            ty,
            const_value,
            resolved_to,
        };

        let called_proc =
            find_called_proc_head(&callee, heads, module_registry, &current_module_key(heads));
        let mut args = arg_syntaxes
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                if matches!(
                    called_proc.and_then(|proc| proc.params.get(index)),
                    Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
                ) && let Some(type_expr) = self.analyze_type_argument_expr(
                    arg,
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                ) {
                    type_expr
                } else {
                    self.analyze_expr(
                        arg,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    )
                }
            })
            .collect::<Vec<_>>();
        if let Some(proc) = called_proc {
            for (arg, param) in args.iter_mut().zip(&proc.params) {
                let expr = std::mem::replace(
                    arg,
                    Expr {
                        expr_id,
                        span: arg.span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    },
                );
                *arg = self.contextualize_expr_type(expr, &param.binding.ty);
            }
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(Box::new(callee), args),
                ty: proc.return_type.clone(),
                const_value: None,
                resolved_to: None,
            });
        }
        if let Some(extern_ty) = extern_proc_type(&callee).cloned() {
            let Type::Proc { params, return_type } = extern_ty else {
                panic!("extern proc value must carry proc type");
            };
            for (arg, param) in args.iter_mut().zip(params) {
                let expr = std::mem::replace(
                    arg,
                    Expr {
                        expr_id,
                        span: arg.span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    },
                );
                *arg = self.contextualize_expr_type(expr, &param.ty);
            }
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(Box::new(callee), args),
                ty: return_type.as_ref().clone(),
                const_value: None,
                resolved_to: None,
            });
        }

        None
    }

    #[allow(clippy::too_many_arguments)]
    fn method_receiver_expr(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        base: &Expr,
        expected_ty: &Type,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Option<Expr> {
        if types_compatible_with_value(expected_ty, &base.ty, base.const_value.as_ref()) {
            return Some(self.contextualize_expr_type(base.clone(), expected_ty));
        }

        let Type::Pointer { pointee, .. } = expected_ty else {
            return None;
        };
        if !types_compatible_with_value(pointee, &base.ty, base.const_value.as_ref()) {
            return None;
        }

        let receiver_syntax =
            syntax::ExprSyntax::AddressOf(Box::new(base_syntax.clone()), base.span);
        let receiver = self.analyze_expr(
            &receiver_syntax,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        );
        if receiver.ty == Type::Unknown {
            return Some(receiver);
        }
        Some(self.contextualize_expr_type(
            Expr {
                expr_id,
                ..receiver
            },
            expected_ty,
        ))
    }

    fn alloc_expr_id(&mut self) -> ExprId {
        let id = self.next_expr_id;
        self.next_expr_id += 1;
        ExprId(id)
    }

    fn finish_expr(&mut self, expr: Expr) -> Expr {
        self.expr_facts.push(ExprFact {
            expr_id: expr.expr_id,
            span: expr.span,
            ty: expr.ty.clone(),
            const_value: expr.const_value.clone(),
            resolved_to: expr.resolved_to.clone(),
        });
        expr
    }

    fn analyze_type_argument_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        current_container_id: ContainerId,
        heads: &[&DeclHead],
        decl_table: &DeclTable,
        module_registry: &ModuleRegistry,
    ) -> Option<Expr> {
        let ty = lower_type_expr_argument(
            expr,
            current_container_id,
            heads,
            decl_table,
            module_registry,
        )?;
        let expr_id = self.alloc_expr_id();
        Some(self.finish_expr(Expr {
            expr_id,
            span: syntax_expr_span(expr),
            kind: ExprKind::Builtin("__type_arg".to_string()),
            ty: Type::Type,
            const_value: Some(Value::Type(ty)),
            resolved_to: None,
        }))
    }

    fn diagnose_runtime_only_value_use(
        &mut self,
        ty: &Type,
        span: Span,
        message: &str,
        ctx: &BodyAnalysisCtx<'_>,
    ) {
        if !ctx.runtime_lowerable || !is_compile_time_only_type(ty) {
            return;
        }

        self.diagnostics.push(Diagnostic::error(
            format!("{message}; got compile-time-only `{}`", ty.display()),
            Some(span),
        ));
    }
}

fn is_compile_time_only_type(ty: &Type) -> bool {
    match ty {
        Type::Type | Type::Allocator | Type::Abi | Type::Proc { .. } | Type::Module(_) => true,
        Type::Option(inner) => is_compile_time_only_type(inner),
        Type::ErrorUnion { error, payload } => {
            is_compile_time_only_type(error) || is_compile_time_only_type(payload)
        }
        _ => false,
    }
}

fn proc_is_runtime_lowerable(head: &ProcHead) -> bool {
    !head.comptime
        && head
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && !is_compile_time_only_type(&head.return_type)
}

fn current_proc_return_type<'a>(
    current_proc_decl_id: DeclId,
    heads: &'a [&'a DeclHead],
) -> &'a Type {
    heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) if proc.decl_id == current_proc_decl_id => Some(&proc.return_type),
            _ => None,
        })
        .unwrap_or(&Type::Unknown)
}

fn current_proc_error_type<'a>(
    current_proc_decl_id: DeclId,
    heads: &'a [&'a DeclHead],
) -> Option<&'a Type> {
    match current_proc_return_type(current_proc_decl_id, heads) {
        Type::ErrorUnion { error, .. } => Some(error.as_ref()),
        _ => None,
    }
}

fn current_proc_is_runtime_lowerable(current_proc_decl_id: DeclId, heads: &[&DeclHead]) -> bool {
    heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) if proc.decl_id == current_proc_decl_id => {
                Some(proc_is_runtime_lowerable(proc))
            }
            _ => None,
        })
        .unwrap_or(true)
}

fn lookup_field_decl<'a>(
    ty: &Type,
    field: &str,
    struct_table: &'a StructTable,
) -> Option<&'a FieldDecl> {
    match ty {
        Type::Aggregate(aggregate) => {
            struct_table
                .get_aggregate(aggregate)
                .and_then(|info| match info.kind {
                    AggregateKind::Struct => info.fields.get(field),
                    AggregateKind::Tag => None,
                })
        }
        _ => None,
    }
}

fn lookup_field_type(
    ty: &Type,
    field: &str,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> Type {
    match ty {
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .and_then(|info| match info.kind {
                AggregateKind::Struct => info.fields.get(field).map(|field| field.ty.clone()),
                AggregateKind::Tag => {
                    diagnostics.push(Diagnostic::error(
                        format!("tag `{}` has no value field `{field}`", aggregate.name),
                        None,
                    ));
                    None
                }
            })
            .unwrap_or(Type::Unknown),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
        } => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: element.clone(),
                mutable: true,
                gc_managed: *gc_managed,
                allocator: *allocator,
            },
            _ => {
                diagnostics.push(Diagnostic::error(
                    format!("slice has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::ManyPointer { .. } => {
            diagnostics.push(Diagnostic::error(
                format!("many-pointer has no field `{field}`"),
                None,
            ));
            Type::Unknown
        }
        Type::String => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
                gc_managed: false,
                allocator: None,
            },
            _ => {
                diagnostics.push(Diagnostic::error(
                    format!("string has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::Unknown => Type::Unknown,
        Type::Option(inner) => {
            diagnostics.push(Diagnostic::error(
                format!(
                    "nullable `{}` has no field `{field}`; handle it with `match` first",
                    ty.display()
                ),
                None,
            ));
            let _ = inner;
            Type::Unknown
        }
        Type::Module(_) => {
            diagnostics.push(Diagnostic::error(
                format!("module containers have no value field `{field}`"),
                None,
            ));
            Type::Unknown
        }
        other => {
            diagnostics.push(Diagnostic::error(
                format!("type `{}` has no field `{field}`", other.display()),
                None,
            ));
            Type::Unknown
        }
    }
}

fn analyze_match_pattern(
    pattern: &syntax::MatchPatternSyntax,
    value_ty: &Type,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> MatchPattern {
    match pattern {
        syntax::MatchPatternSyntax::Wildcard(span) => MatchPattern::Wildcard(*span),
        syntax::MatchPatternSyntax::TagVariant {
            name,
            binding,
            span,
        } => {
            let (variant_ty, tag_name) = if matches!(value_ty, Type::Unknown) {
                (Type::Unknown, None)
            } else {
                match tagged_variant_payload_type(value_ty, name, struct_table) {
                    Ok(Some((payload_ty, owner_name))) => (payload_ty.clone(), Some(owner_name)),
                    Ok(None) => {
                        diagnostics.push(Diagnostic::error(
                            format!(
                                "variant pattern `.{name}` is not compatible with `{}`",
                                value_ty.display()
                            ),
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                    Err(owner_name) => {
                        let message = if owner_name == "error union" {
                            format!("error union has no variant `{name}`")
                        } else {
                            format!("tag `{owner_name}` has no variant `{name}`")
                        };
                        diagnostics.push(Diagnostic::error(message, Some(*span)));
                        (Type::Unknown, Some(owner_name))
                    }
                }
            };
            if matches!(variant_ty, Type::Unit) && binding.is_some() {
                let tag_prefix = tag_name.unwrap_or("tag");
                diagnostics.push(Diagnostic::error(
                    format!("tag variant `{tag_prefix}.{name}` has no payload; use `.{name}`"),
                    Some(*span),
                ));
            }
            if !matches!(variant_ty, Type::Unit | Type::Unknown) && binding.is_none() {
                let tag_prefix = tag_name.unwrap_or("tag");
                diagnostics.push(Diagnostic::error(
                    format!(
                        "tag variant `{tag_prefix}.{name}` requires a capture like `.{name} |value|`"
                    ),
                    Some(*span),
                ));
            }
            let binding = match binding {
                Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) => None,
                Some(syntax::OptionPatternBindingSyntax::Name(binding_name, binding_span)) => {
                    Some(Binding {
                        name: binding_name.clone(),
                        definition_span: *binding_span,
                        note: None,
                        ty: variant_ty,
                        mutable: false,
                    })
                }
                None => None,
            };
            MatchPattern::TagVariant {
                name: name.clone(),
                binding,
                span: *span,
            }
        }
        syntax::MatchPatternSyntax::OptionNone(span) => {
            if !matches!(value_ty, Type::Option(_) | Type::Unknown) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "`None` match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::OptionNone(*span)
        }
        syntax::MatchPatternSyntax::OptionSome { binding, span } => {
            let inner_ty = match value_ty {
                Type::Option(inner) => inner.as_ref().clone(),
                Type::Unknown => Type::Unknown,
                other => {
                    diagnostics.push(Diagnostic::error(
                        format!(
                            "`Some(...)` match pattern is not compatible with `{}`",
                            other.display()
                        ),
                        Some(*span),
                    ));
                    Type::Unknown
                }
            };
            let binding = match binding {
                syntax::OptionPatternBindingSyntax::Wildcard(_) => None,
                syntax::OptionPatternBindingSyntax::Name(name, binding_span) => Some(Binding {
                    name: name.clone(),
                    definition_span: *binding_span,
                    note: None,
                    ty: inner_ty,
                    mutable: false,
                }),
            };
            MatchPattern::OptionSome {
                binding,
                span: *span,
            }
        }
        syntax::MatchPatternSyntax::Int(value, span) => {
            if !types_compatible_with_value(value_ty, &Type::ConstInt, Some(&Value::Int(*value))) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "match pattern `{value}` is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::Int(*value, *span)
        }
        syntax::MatchPatternSyntax::Bool(value, span) => {
            if *value_ty != Type::Bool && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "boolean match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::Bool(*value, *span)
        }
        syntax::MatchPatternSyntax::String(value, span) => {
            if *value_ty != Type::String && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "string match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::String(value.clone(), *span)
        }
    }
}

fn lower_binary_op(op: syntax::BinaryOpSyntax) -> Option<BinaryOp> {
    Some(match op {
        syntax::BinaryOpSyntax::Eq => return None,
        syntax::BinaryOpSyntax::Add => BinaryOp::Add,
        syntax::BinaryOpSyntax::Sub => BinaryOp::Sub,
        syntax::BinaryOpSyntax::Mul => BinaryOp::Mul,
        syntax::BinaryOpSyntax::Div => BinaryOp::Div,
        syntax::BinaryOpSyntax::Rem => BinaryOp::Rem,
        syntax::BinaryOpSyntax::AddWrap => BinaryOp::AddWrap,
        syntax::BinaryOpSyntax::SubWrap => BinaryOp::SubWrap,
        syntax::BinaryOpSyntax::MulWrap => BinaryOp::MulWrap,
        syntax::BinaryOpSyntax::BitAnd => BinaryOp::BitAnd,
        syntax::BinaryOpSyntax::BitOr => BinaryOp::BitOr,
        syntax::BinaryOpSyntax::BitXor => BinaryOp::BitXor,
        syntax::BinaryOpSyntax::BitShl => BinaryOp::BitShl,
        syntax::BinaryOpSyntax::BitShr => BinaryOp::BitShr,
        syntax::BinaryOpSyntax::BitRotL => BinaryOp::BitRotL,
        syntax::BinaryOpSyntax::BitRotR => BinaryOp::BitRotR,
    })
}

fn lower_compare_op(op: syntax::BinaryOpSyntax) -> Option<CompareOp> {
    match op {
        syntax::BinaryOpSyntax::Eq => Some(CompareOp::Eq),
        _ => None,
    }
}

fn analyze_binary_expr(
    lhs: &Expr,
    op: BinaryOp,
    rhs: &Expr,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>) {
    let Some(common_ty) = resolve_binary_type(lhs, rhs, op, diagnostics, span) else {
        return (Type::Unknown, None);
    };

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), Type::ConstInt) => {
            eval_const_int_binary(*left, op, *right, diagnostics, span).map(Value::Int)
        }
        _ => None,
    };

    (common_ty, const_value)
}

fn analyze_compare_expr(
    lhs: &Expr,
    op: CompareOp,
    rhs: &Expr,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>) {
    let Some(common_ty) = resolve_compare_type(lhs, rhs, diagnostics, span) else {
        return (Type::Unknown, None);
    };

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), ty) if is_integer_like(ty) => {
            Some(Value::Bool(match op {
                CompareOp::Eq => left == right,
            }))
        }
        (Some(Value::Bool(left)), Some(Value::Bool(right)), Type::Bool) => {
            Some(Value::Bool(match op {
                CompareOp::Eq => left == right,
            }))
        }
        _ => None,
    };

    (Type::Bool, const_value)
}

fn resolve_binary_type(
    lhs: &Expr,
    rhs: &Expr,
    op: BinaryOp,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<Type> {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        return Some(Type::ConstInt);
    }

    let result_ty = if lhs.ty == Type::ConstInt {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    };

    if matches!(result_ty, Type::Unknown | Type::ConstInt) {
        diagnostics.push(Diagnostic::error(
            "operator operands could not be typed",
            Some(span),
        ));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "operator operands `{}` and `{}` are not compatible",
                lhs.ty.display(),
                rhs.ty.display()
            ),
            Some(span),
        ));
        return None;
    }

    if is_wrapping_op(op) || is_bitwise_op(op) {
        if !is_integer_like(&result_ty) {
            diagnostics.push(Diagnostic::error(
                "wrapping and bitwise operators require integer operands",
                Some(span),
            ));
            return None;
        }
    } else if !is_numeric_like(&result_ty) {
        diagnostics.push(Diagnostic::error(
            "arithmetic operators require numeric operands",
            Some(span),
        ));
        return None;
    }

    Some(result_ty)
}

fn resolve_compare_type(
    lhs: &Expr,
    rhs: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<Type> {
    let result_ty = if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        Type::ConstInt
    } else if lhs.ty == Type::ConstInt {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    };

    if matches!(result_ty, Type::Unknown | Type::ConstInt) && !(lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt) {
        diagnostics.push(Diagnostic::error(
            "comparison operands could not be typed",
            Some(span),
        ));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "comparison operands `{}` and `{}` are not compatible",
                lhs.ty.display(),
                rhs.ty.display()
            ),
            Some(span),
        ));
        return None;
    }

    if !(is_integer_like(&result_ty) || result_ty == Type::Bool) {
        diagnostics.push(Diagnostic::error(
            "comparison operators currently require integer or bool operands",
            Some(span),
        ));
        return None;
    }

    Some(result_ty)
}

fn eval_const_int_binary(
    lhs: i64,
    op: BinaryOp,
    rhs: i64,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<i64> {
    match op {
        BinaryOp::Add => lhs.checked_add(rhs),
        BinaryOp::Sub => lhs.checked_sub(rhs),
        BinaryOp::Mul => lhs.checked_mul(rhs),
        BinaryOp::Div => {
            if rhs == 0 {
                diagnostics.push(Diagnostic::error(
                    "divide by zero in compile-time constant",
                    Some(span),
                ));
                None
            } else {
                lhs.checked_div(rhs)
            }
        }
        BinaryOp::Rem => {
            if rhs == 0 {
                diagnostics.push(Diagnostic::error(
                    "modulo by zero in compile-time constant",
                    Some(span),
                ));
                None
            } else {
                lhs.checked_rem(rhs)
            }
        }
        BinaryOp::AddWrap => Some(lhs.wrapping_add(rhs)),
        BinaryOp::SubWrap => Some(lhs.wrapping_sub(rhs)),
        BinaryOp::MulWrap => Some(lhs.wrapping_mul(rhs)),
        BinaryOp::BitAnd => Some(lhs & rhs),
        BinaryOp::BitOr => Some(lhs | rhs),
        BinaryOp::BitXor => Some(lhs ^ rhs),
        BinaryOp::BitShl => u32::try_from(rhs).ok().map(|rhs| lhs.wrapping_shl(rhs)),
        BinaryOp::BitShr => u32::try_from(rhs).ok().map(|rhs| lhs.wrapping_shr(rhs)),
        BinaryOp::BitRotL => u32::try_from(rhs).ok().map(|rhs| lhs.rotate_left(rhs)),
        BinaryOp::BitRotR => u32::try_from(rhs).ok().map(|rhs| lhs.rotate_right(rhs)),
    }
    .or_else(|| {
        diagnostics.push(Diagnostic::error(
            "compile-time integer operation overflowed or was invalid",
            Some(span),
        ));
        None
    })
}

fn is_wrapping_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::AddWrap | BinaryOp::SubWrap | BinaryOp::MulWrap
    )
}

fn is_bitwise_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::BitShl
            | BinaryOp::BitShr
            | BinaryOp::BitRotL
            | BinaryOp::BitRotR
    )
}

fn is_integer_like(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Isize
            | Type::Usize
            | Type::ConstInt
    )
}

fn is_numeric_like(ty: &Type) -> bool {
    is_integer_like(ty) || matches!(ty, Type::F32 | Type::F64)
}

fn types_compatible_with_value(
    expected: &Type,
    actual: &Type,
    const_value: Option<&Value>,
) -> bool {
    if expected == actual {
        return true;
    }

    match (expected, actual, const_value) {
        (
            Type::Proc {
                params: expected_params,
                return_type: expected_return,
            },
            Type::Proc {
                params: actual_params,
                return_type: actual_return,
            },
            _,
        ) => {
            expected_params.len() == actual_params.len()
                && expected_params.iter().zip(actual_params).all(|(expected, actual)| {
                    types_compatible_with_value(&expected.ty, &actual.ty, None)
                })
                && types_compatible_with_value(expected_return, actual_return, None)
        }
        (Type::Option(expected_inner), Type::Option(actual_inner), const_value) => {
            match const_value {
                Some(Value::OptionNone) => true,
                Some(Value::OptionSome(inner_value)) => {
                    types_compatible_with_value(expected_inner, actual_inner, Some(inner_value))
                }
                _ => {
                    matches!(actual_inner.as_ref(), Type::Unknown)
                        || types_compatible_with_value(expected_inner, actual_inner, None)
                }
            }
        }
        (
            Type::Slice {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
            _,
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && expected_gc_managed == actual_gc_managed
                && allocator_policies_compatible(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        (
            Type::ManyPointer {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::ManyPointer {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
            _,
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && expected_gc_managed == actual_gc_managed
                && allocator_policies_compatible(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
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
            _,
        ) => {
            (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_policies_compatible(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_pointee, actual_pointee, None)
        }
        (
            Type::ErrorUnion {
                error: expected_error,
                payload: expected_payload,
            },
            Type::ErrorUnion {
                error: actual_error,
                payload: actual_payload,
            },
            _,
        ) => {
            types_compatible_with_value(expected_error, actual_error, None)
                && types_compatible_with_value(expected_payload, actual_payload, None)
        }
        (Type::ErrorUnion { error, payload }, actual, _) => {
            types_compatible_with_value(payload, actual, const_value)
                || types_compatible_with_value(error, actual, const_value)
        }
        (target, Type::ConstInt, Some(Value::Int(value))) => can_coerce_const_int(*value, target),
        _ => false,
    }
}

fn allocator_policies_compatible(
    expected: Option<AllocatorKind>,
    actual: Option<AllocatorKind>,
) -> bool {
    expected == actual
}

fn nullable_to_nonnullable_message(expected: &Type, actual: &Type, fallback: String) -> String {
    match actual {
        Type::Option(inner)
            if !matches!(expected, Type::Option(_) | Type::Unknown)
                && (types_compatible_with_value(expected, inner, None)
                    || matches!(inner.as_ref(), Type::Unknown)) =>
        {
            format!(
                "Expected `{}`. Found nullable `{}` instead. Handle `?T` with `match` first.",
                expected.display(),
                actual.display()
            )
        }
        _ => fallback,
    }
}

fn error_union_message(expected: &Type, actual: &Type, fallback: String) -> String {
    match actual {
        Type::ErrorUnion { payload, .. }
            if !matches!(expected, Type::ErrorUnion { .. } | Type::Unknown)
                && (types_compatible_with_value(expected, payload, None)
                    || matches!(payload.as_ref(), Type::Unknown)) =>
        {
            format!(
                "Expected `{}`. Found `{}` instead. Handle the error union with `try`, `catch`, or `match`.",
                expected.display(),
                actual.display()
            )
        }
        _ => fallback,
    }
}

fn block_guarantees_give_or_return(block: &Block, struct_table: &StructTable) -> bool {
    let Some(last) = block.statements.last() else {
        return false;
    };
    statement_guarantees_give_or_return(last, struct_table)
}

fn statement_guarantees_give_or_return(statement: &Stmt, struct_table: &StructTable) -> bool {
    match statement {
        Stmt::Give { .. } | Stmt::Return { .. } => true,
        Stmt::Match { value, arms, .. } => {
            match_is_exhaustive(&value.ty, arms, struct_table)
                && arms
                    .iter()
                    .all(|arm| block_guarantees_give_or_return(&arm.block, struct_table))
        }
        _ => false,
    }
}

fn match_is_exhaustive(value_ty: &Type, arms: &[MatchArm], struct_table: &StructTable) -> bool {
    let mut saw_wildcard = false;
    let mut saw_true = false;
    let mut saw_false = false;
    let mut saw_option_none = false;
    let mut saw_option_some = false;
    let mut seen_tag_variants = HashSet::new();

    for arm in arms {
        match &arm.pattern {
            MatchPattern::Wildcard(_) => saw_wildcard = true,
            MatchPattern::Bool(true, _) => saw_true = true,
            MatchPattern::Bool(false, _) => saw_false = true,
            MatchPattern::OptionNone(_) => saw_option_none = true,
            MatchPattern::OptionSome { .. } => saw_option_some = true,
            MatchPattern::TagVariant { name, .. } => {
                seen_tag_variants.insert(name.clone());
            }
            MatchPattern::Int(_, _) | MatchPattern::String(_, _) => {}
        }
    }

    patterns_cover_type(
        value_ty,
        saw_wildcard,
        saw_true,
        saw_false,
        saw_option_none,
        saw_option_some,
        &seen_tag_variants,
        struct_table,
    )
}

fn patterns_cover_type(
    value_ty: &Type,
    saw_wildcard: bool,
    saw_true: bool,
    saw_false: bool,
    saw_option_none: bool,
    saw_option_some: bool,
    seen_tag_variants: &HashSet<String>,
    struct_table: &StructTable,
) -> bool {
    saw_wildcard
        || (matches!(value_ty, Type::Bool) && saw_true && saw_false)
        || (matches!(value_ty, Type::Option(_)) && saw_option_none && saw_option_some)
        || tagged_variant_names(value_ty, struct_table).is_some_and(|variant_names| {
            variant_names
                .into_iter()
                .all(|variant_name| seen_tag_variants.contains(variant_name))
        })
}

fn tagged_variant_payload_type<'a>(
    value_ty: &'a Type,
    variant_name: &str,
    struct_table: &'a StructTable,
) -> Result<Option<(&'a Type, &'a str)>, &'a str> {
    match value_ty {
        Type::ErrorUnion { error, payload } => match variant_name {
            "err" => Ok(Some((error.as_ref(), "error union"))),
            "ok" => Ok(Some((payload.as_ref(), "error union"))),
            _ => Err("error union"),
        },
        Type::Aggregate(tag) => match struct_table.get_aggregate(tag) {
            Some(info) if matches!(info.kind, AggregateKind::Tag) => {
                match info.fields.get(variant_name) {
                    Some(field) => Ok(Some((&field.ty, tag.name.as_str()))),
                    None => Err(tag.name.as_str()),
                }
            }
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn tagged_variant_names<'a>(
    value_ty: &'a Type,
    struct_table: &'a StructTable,
) -> Option<Vec<&'a str>> {
    match value_ty {
        Type::ErrorUnion { .. } => Some(vec!["err", "ok"]),
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .filter(|info| matches!(info.kind, AggregateKind::Tag))
            .map(|info| info.fields.keys().map(String::as_str).collect()),
        _ => None,
    }
}

fn wrap_expr_for_expected_type(expr: &Expr, expected: &Type) -> Option<Expr> {
    let Type::ErrorUnion { error, payload } = expected else {
        return None;
    };
    let kind = if types_compatible_with_value(payload, &expr.ty, expr.const_value.as_ref()) {
        ExprKind::ErrorUnionOk(Box::new(expr.clone()))
    } else if types_compatible_with_value(error, &expr.ty, expr.const_value.as_ref()) {
        ExprKind::ErrorUnionErr(Box::new(expr.clone()))
    } else {
        return None;
    };
    Some(Expr {
        expr_id: expr.expr_id,
        span: expr.span,
        kind,
        ty: expected.clone(),
        const_value: None,
        resolved_to: None,
    })
}

fn can_coerce_const_int(value: i64, target: &Type) -> bool {
    match target {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 | Type::Isize => true,
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 | Type::Usize => u64::try_from(value).is_ok(),
        Type::F32 | Type::F64 => true,
        _ => false,
    }
}

fn resolve_for_range_type(
    start: &Expr,
    end: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Type {
    let ty = match (&start.ty, &end.ty) {
        (Type::Unknown, _) | (_, Type::Unknown) => Type::Unknown,
        (Type::ConstInt, Type::ConstInt) => Type::Isize,
        (Type::ConstInt, other) => other.clone(),
        (other, Type::ConstInt) => other.clone(),
        (lhs, rhs) if lhs == rhs => lhs.clone(),
        _ => {
            diagnostics.push(Diagnostic::error(
                format!(
                    "`for` range bounds `{}` and `{}` are not compatible",
                    start.ty.display(),
                    end.ty.display()
                ),
                Some(span),
            ));
            Type::Unknown
        }
    };

    if ty != Type::Unknown && !is_integer_like(&ty) {
        diagnostics.push(Diagnostic::error(
            format!(
                "`for` ranges require integer bounds, got `{}`",
                ty.display()
            ),
            Some(span),
        ));
        return Type::Unknown;
    }

    if ty != Type::Unknown
        && (!types_compatible_with_value(&ty, &start.ty, start.const_value.as_ref())
            || !types_compatible_with_value(&ty, &end.ty, end.const_value.as_ref()))
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "`for` range bounds `{}` and `{}` are not compatible with `{}`",
                start.ty.display(),
                end.ty.display(),
                ty.display()
            ),
            Some(span),
        ));
        return Type::Unknown;
    }

    ty
}

pub(crate) fn syntax_expr_span(expr: &syntax::ExprSyntax) -> Span {
    match expr {
        syntax::ExprSyntax::Int(_, span)
        | syntax::ExprSyntax::Bool(_, span)
        | syntax::ExprSyntax::String(_, span)
        | syntax::ExprSyntax::StructType(_, span)
        | syntax::ExprSyntax::StructValue(_, _, span)
        | syntax::ExprSyntax::AddressOf(_, span)
        | syntax::ExprSyntax::Deref(_, span)
        | syntax::ExprSyntax::TagValue(_, _, span)
        | syntax::ExprSyntax::Index(_, _, span)
        | syntax::ExprSyntax::Not(_, span)
        | syntax::ExprSyntax::Try(_, span)
        | syntax::ExprSyntax::OrElse(_, _, span)
        | syntax::ExprSyntax::Catch { span, .. }
        | syntax::ExprSyntax::Neg(_, span)
        | syntax::ExprSyntax::Binary(_, _, _, span) => *span,
        syntax::ExprSyntax::Type(ty) => match ty {
            syntax::TypeSyntax::Named { span, .. }
            | syntax::TypeSyntax::Path { span, .. }
            | syntax::TypeSyntax::Call { span, .. }
            | syntax::TypeSyntax::BuiltinCall { span, .. }
            | syntax::TypeSyntax::Slice { span, .. }
            | syntax::TypeSyntax::ManyPointer { span, .. }
            | syntax::TypeSyntax::Option { span, .. }
            | syntax::TypeSyntax::ErrorUnion { span, .. }
            | syntax::TypeSyntax::Pointer { span, .. }
            | syntax::TypeSyntax::Proc { span, .. } => *span,
        },
        syntax::ExprSyntax::Name(name) | syntax::ExprSyntax::InferredMember(name) => name.span,
        syntax::ExprSyntax::Builtin(name) => name.span,
        syntax::ExprSyntax::Field(_, field) => field.span,
        syntax::ExprSyntax::Call(callee, args) => args
            .last()
            .map(syntax_expr_span)
            .unwrap_or_else(|| syntax_expr_span(callee)),
    }
}

fn expr_place_is_mutable(expr: &Expr, struct_table: &StructTable, env: &ScopeStack) -> bool {
    match &expr.kind {
        ExprKind::Name(name) => env
            .get(name)
            .map(|binding| binding.mutable)
            .unwrap_or(false),
        ExprKind::Deref(base) => match &base.ty {
            Type::Pointer { mutable, .. } => *mutable,
            _ => false,
        },
        ExprKind::Field(base, field) => {
            expr_place_is_mutable(base, struct_table, env)
                && lookup_field_decl(&base.ty, field, struct_table).is_some()
        }
        ExprKind::SliceIndex(base, _) => matches!(base.ty, Type::Slice { .. }) && expr_is_place(base),
        _ => false,
    }
}

fn expr_is_place(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) => true,
        ExprKind::Deref(base) => matches!(base.ty, Type::Pointer { .. } | Type::Unknown),
        ExprKind::Field(base, _) => expr_is_place(base),
        ExprKind::SliceIndex(base, _) => expr_is_place(base),
        _ => false,
    }
}

impl ScopeStack {
    fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        assert!(self.scopes.len() > 1, "cannot pop root scope");
        self.scopes.pop();
    }

    fn insert(&mut self, name: String, binding: BindingInfo) {
        self.scopes
            .last_mut()
            .expect("scope stack must have a current scope")
            .insert(name, binding);
    }

    fn get(&self, name: &str) -> Option<&BindingInfo> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }
}

pub(crate) fn lower_type(ty: &syntax::TypeSyntax) -> Type {
    match ty {
        syntax::TypeSyntax::Named { name, .. } if name == "type" => Type::Type,
        syntax::TypeSyntax::Named { name, .. } if name == "Allocator" => Type::Allocator,
        syntax::TypeSyntax::Named { name, .. } if name == "Abi" => Type::Abi,
        syntax::TypeSyntax::Named { name, .. } if name == "bool" => Type::Bool,
        syntax::TypeSyntax::Named { name, .. } if name == "i8" => Type::I8,
        syntax::TypeSyntax::Named { name, .. } if name == "i16" => Type::I16,
        syntax::TypeSyntax::Named { name, .. } if name == "i32" => Type::I32,
        syntax::TypeSyntax::Named { name, .. } if name == "i64" => Type::I64,
        syntax::TypeSyntax::Named { name, .. } if name == "u8" => Type::U8,
        syntax::TypeSyntax::Named { name, .. } if name == "u16" => Type::U16,
        syntax::TypeSyntax::Named { name, .. } if name == "u32" => Type::U32,
        syntax::TypeSyntax::Named { name, .. } if name == "u64" => Type::U64,
        syntax::TypeSyntax::Named { name, .. } if name == "isize" => Type::Isize,
        syntax::TypeSyntax::Named { name, .. } if name == "usize" => Type::Usize,
        syntax::TypeSyntax::Named { name, .. } if name == "f32" => Type::F32,
        syntax::TypeSyntax::Named { name, .. } if name == "f64" => Type::F64,
        syntax::TypeSyntax::Named { name, .. } if name == "string" => Type::String,
        syntax::TypeSyntax::Named { name, .. } if name == "void" => Type::Unit,
        syntax::TypeSyntax::Named { name, .. } => {
            Type::Aggregate(AggregateType::unresolved(name.clone()))
        }
        syntax::TypeSyntax::Path { segments, .. } => Type::Aggregate(AggregateType::unresolved(
            segments
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
        )),
        syntax::TypeSyntax::Call { .. } => {
            Type::Aggregate(AggregateType::unresolved(format_type_syntax(ty)))
        }
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => {
            lower_builtin_type_syntax(&builtin.name, args)
        }
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            ..
        } => Type::Slice {
            element: Arc::new(lower_type(element)),
            zero_terminated: *zero_terminated,
            gc_managed: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone())))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone()))),
        },
        syntax::TypeSyntax::ManyPointer {
            element,
            allocator,
            zero_terminated,
            ..
        } => Type::ManyPointer {
            element: Arc::new(lower_type(element)),
            zero_terminated: *zero_terminated,
            gc_managed: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone())))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone()))),
        },
        syntax::TypeSyntax::Option { inner, .. } => Type::Option(Arc::new(lower_type(inner))),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Type::ErrorUnion {
            error: Arc::new(lower_type(error)),
            payload: Arc::new(lower_type(payload)),
        },
        syntax::TypeSyntax::Pointer {
            pointee,
            mutable,
            allocator,
            ..
        } => Type::Pointer {
            pointee: Arc::new(lower_type(pointee)),
            mutable: *mutable,
            gc_managed: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone())))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone()))),
        },
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => Type::Proc {
            params: params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.name.clone(),
                    ty: lower_type(&param.ty),
                })
                .collect(),
            return_type: Arc::new(
                return_type
                    .as_ref()
                    .map(|ty| lower_type(ty))
                    .unwrap_or(Type::Unit),
            ),
        },
    }
}

pub fn format_type_syntax(ty: &syntax::TypeSyntax) -> String {
    match ty {
        syntax::TypeSyntax::Named { name, .. } => name.clone(),
        syntax::TypeSyntax::Path { segments, .. } => segments
            .iter()
            .map(|segment| segment.name.as_str())
            .collect::<Vec<_>>()
            .join("."),
        syntax::TypeSyntax::Call { callee, args, .. } => format!(
            "{}({})",
            callee
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => format!(
            "@{}({})",
            builtin.name,
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            ..
        } => {
            let prefix = if *zero_terminated { "[:0]" } else { "[]" };
            if let Some(allocator) = allocator {
                format!("{prefix}({}){}", format_comptime_arg_syntax(allocator), format_type_syntax(element))
            } else {
                format!("{prefix}{}", format_type_syntax(element))
            }
        }
        syntax::TypeSyntax::ManyPointer {
            element,
            allocator,
            zero_terminated,
            ..
        } => {
            let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
            if let Some(allocator) = allocator {
                format!("{prefix}({}){}", format_comptime_arg_syntax(allocator), format_type_syntax(element))
            } else {
                format!("{prefix}{}", format_type_syntax(element))
            }
        }
        syntax::TypeSyntax::Option { inner, .. } => format!("?{}", format_type_syntax(inner)),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
            format!(
                "{}!{}",
                format_type_syntax(error),
                format_type_syntax(payload)
            )
        }
        syntax::TypeSyntax::Pointer {
            pointee,
            mutable,
            allocator,
            ..
        } => {
            if *mutable {
                if let Some(allocator) = allocator {
                    format!("^mut ({}){}", format_comptime_arg_syntax(allocator), format_type_syntax(pointee))
                } else {
                    format!("^mut {}", format_type_syntax(pointee))
                }
            } else {
                if let Some(allocator) = allocator {
                    format!("^({}){}", format_comptime_arg_syntax(allocator), format_type_syntax(pointee))
                } else {
                    format!("^{}", format_type_syntax(pointee))
                }
            }
        }
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => format!(
            "proc({}) {}",
            params
                .iter()
                .map(|param| format!("{}: {}", param.name, format_type_syntax(&param.ty)))
                .collect::<Vec<_>>()
                .join(", "),
            return_type
                .as_ref()
                .map(|ty| format_type_syntax(ty))
                .unwrap_or_else(|| "void".to_string())
        ),
    }
}

fn resolve_type_reference(
    ty: &syntax::TypeSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    match ty {
        syntax::TypeSyntax::Call { args, .. } => {
            for arg in args {
                if let Some(reference) = resolve_type_reference_in_expr(
                    arg,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::TypeSyntax::BuiltinCall { args, .. } => args.iter().find_map(|arg| {
            resolve_type_reference_in_expr(arg, struct_table, decl_table, current_container_id)
        }),
        syntax::TypeSyntax::Path { segments, span } => {
            let Some(last) = segments.last() else {
                return None;
            };
            decl_table
                .resolve_in_scope(current_container_id, &last.name)
                .and_then(|decl| {
                    struct_table.get_aggregate(match &decl.ty {
                        Type::Aggregate(aggregate) => aggregate,
                        _ => return None,
                    })
                })
                .map(|info| TypeReference {
                    span: *span,
                    name: format_type_syntax(ty),
                    definition_span: info.definition_span,
                })
        }
        syntax::TypeSyntax::Named { name, span }
            if !matches!(
                name.as_str(),
                "type"
                    | "Allocator"
                    | "Abi"
                    | "bool"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "isize"
                    | "usize"
                    | "f32"
                    | "f64"
                    | "string"
            ) =>
        {
            decl_table
                .resolve_in_scope(current_container_id, name)
                .and_then(|decl| {
                    struct_table.get_aggregate(match &decl.ty {
                        Type::Aggregate(aggregate) => aggregate,
                        _ => return None,
                    })
                })
                .map(|info| TypeReference {
                    span: *span,
                    name: name.clone(),
                    definition_span: info.definition_span,
                })
        }
        syntax::TypeSyntax::Slice { element, .. }
        | syntax::TypeSyntax::ManyPointer { element, .. }
        | syntax::TypeSyntax::Option { inner: element, .. }
        | syntax::TypeSyntax::Pointer {
            pointee: element, ..
        } => resolve_type_reference(element, struct_table, decl_table, current_container_id),
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => params
            .iter()
            .find_map(|param| {
                resolve_type_reference(&param.ty, struct_table, decl_table, current_container_id)
            })
            .or_else(|| {
                return_type.as_ref().and_then(|ty| {
                    resolve_type_reference(ty, struct_table, decl_table, current_container_id)
                })
            }),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
            resolve_type_reference(error, struct_table, decl_table, current_container_id).or_else(
                || resolve_type_reference(payload, struct_table, decl_table, current_container_id),
            )
        }
        _ => None,
    }
}

fn resolve_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    match expr {
        syntax::ExprSyntax::StructType(members, _) => {
            for member in members {
                if let syntax::StructMemberSyntax::Field(field) = member
                    && let Some(reference) = resolve_type_reference(
                        &field.ty,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::StructValue(ty, fields, _) => {
            if let Some(reference) =
                resolve_type_reference(ty, struct_table, decl_table, current_container_id)
            {
                return Some(reference);
            }
            for field in fields {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &field.value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::Type(ty) => {
            resolve_type_reference(ty, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Call(callee, args) => {
            if let Some(reference) = resolve_type_reference_in_expr(
                callee,
                struct_table,
                decl_table,
                current_container_id,
            ) {
                return Some(reference);
            }
            for arg in args {
                if let Some(reference) = resolve_type_reference_in_expr(
                    arg,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::TagValue(callee, value, _) => {
            resolve_type_reference_in_expr(callee, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    value.as_ref().and_then(|value| {
                        resolve_type_reference_in_expr(
                            value,
                            struct_table,
                            decl_table,
                            current_container_id,
                        )
                    })
                })
        }
        syntax::ExprSyntax::Try(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::OrElse(inner, fallback, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    resolve_type_reference_in_expr(
                        fallback,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
        }
        syntax::ExprSyntax::Catch { expr, block, .. } => {
            resolve_type_reference_in_expr(expr, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    let mut refs = Vec::new();
                    collect_block_type_references(
                        block,
                        struct_table,
                        decl_table,
                        current_container_id,
                        &mut refs,
                    );
                    refs.into_iter().next()
                })
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Field(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Index(inner, index, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    resolve_type_reference_in_expr(
                        index,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
        }
        syntax::ExprSyntax::Neg(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Not(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
            resolve_type_reference_in_expr(lhs, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    resolve_type_reference_in_expr(
                        rhs,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
        }
        syntax::ExprSyntax::Name(name)
            if !matches!(
                name.name.as_str(),
                "type"
                    | "bool"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "isize"
                    | "usize"
                    | "f32"
                    | "f64"
                    | "string"
            ) =>
        {
            decl_table
                .resolve_in_scope(current_container_id, &name.name)
                .and_then(|decl| {
                    struct_table.get_aggregate(match &decl.ty {
                        Type::Aggregate(aggregate) => aggregate,
                        _ => return None,
                    })
                })
                .map(|info| TypeReference {
                    span: name.span,
                    name: name.name.clone(),
                    definition_span: info.definition_span,
                })
        }
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::Name(_)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_) => None,
    }
}

fn collect_block_type_references(
    block: &syntax::BlockSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for statement in &block.statements {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                if let Some(ty) = &binding.ty
                    && let Some(reference) =
                        resolve_type_reference(ty, struct_table, decl_table, current_container_id)
                {
                    refs.push(reference);
                }
            }
            syntax::StmtSyntax::Match(match_stmt) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &match_stmt.value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
                for arm in &match_stmt.arms {
                    collect_block_type_references(
                        &arm.block,
                        struct_table,
                        decl_table,
                        current_container_id,
                        refs,
                    );
                }
            }
            syntax::StmtSyntax::Give(expr) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    expr,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::StmtSyntax::For(for_stmt) => {
                match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => {
                        if let Some(reference) = resolve_type_reference_in_expr(
                            expr,
                            struct_table,
                            decl_table,
                            current_container_id,
                        ) {
                            refs.push(reference);
                        }
                    }
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        if let Some(reference) = resolve_type_reference_in_expr(
                            start,
                            struct_table,
                            decl_table,
                            current_container_id,
                        ) {
                            refs.push(reference);
                        }
                        if let Some(reference) = resolve_type_reference_in_expr(
                            end,
                            struct_table,
                            decl_table,
                            current_container_id,
                        ) {
                            refs.push(reference);
                        }
                    }
                }
                collect_block_type_references(
                    &for_stmt.body,
                    struct_table,
                    decl_table,
                    current_container_id,
                    refs,
                );
            }
            _ => {}
        }
    }
}

fn current_module_key(heads: &[&DeclHead]) -> ModuleKey {
    heads
        .first()
        .map(|head| head.canonical_module_key())
        .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string()))
}

fn can_resolve_container_member(base: &Expr) -> bool {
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

fn resolve_container_member(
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

fn resolve_current_module_member(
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

fn resolve_module_member(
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

fn evaluate_builtin_call(
    callee: &Expr,
    args: &[Expr],
    current_module: &ModuleKey,
    current_container_id: ContainerId,
    heads: &[&DeclHead],
    _module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match &callee.kind {
        ExprKind::Builtin(name) if name == "withGC" => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@withGC expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(name) if name == "create" => {
            let Some(allocator) =
                builtin_allocator_argument("@create", callee.span, args, 2, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let Some(type_arg) = args.get(1) else {
                return (Type::Unknown, None, None);
            };
            let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@create expects a type as its second argument",
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !gc_allocatable_type(element_ty) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@create cannot allocate compile-time-only `{}`",
                        element_ty.display()
                    ),
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Pointer {
                    pointee: Arc::new(element_ty.clone()),
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                },
                None,
                None,
            )
        }
        ExprKind::Builtin(name) if name == "alloc" => {
            let Some(allocator) =
                builtin_allocator_argument("@alloc", callee.span, args, 3, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let Some(type_arg) = args.get(1) else {
                return (Type::Unknown, None, None);
            };
            let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@alloc expects a type as its second argument",
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !gc_allocatable_type(element_ty) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@alloc cannot allocate compile-time-only `{}`",
                        element_ty.display()
                    ),
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(length) = args.get(2) else {
                return (Type::Unknown, None, None);
            };
            if !gc_length_argument_valid(length) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@alloc length expects an integer value, got `{}`",
                        length.ty.display()
                    ),
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(length.const_value, Some(Value::Int(value)) if value < 0) {
                diagnostics.push(Diagnostic::error(
                    "@alloc length cannot be negative",
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Slice {
                    element: Arc::new(element_ty.clone()),
                    zero_terminated: false,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                },
                None,
                None,
            )
        }
        ExprKind::Builtin(name) if name == "collect" => {
            let Some(allocator) =
                builtin_allocator_argument("@collect", callee.span, args, 1, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            if !matches!(allocator, AllocatorKind::Gc) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@collect currently only supports `{}`",
                        AllocatorKind::Gc.display()
                    ),
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Usize, None, None)
        }
        ExprKind::Builtin(name) if name == "realloc" => {
            let Some(allocator) =
                builtin_allocator_argument("@realloc", callee.span, args, 3, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            if matches!(allocator, AllocatorKind::Arena | AllocatorKind::Stack) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@realloc currently does not support `{}`",
                        allocator.display()
                    ),
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(value) = args.get(1) else {
                return (Type::Unknown, None, None);
            };
            let Type::Slice {
                element,
                zero_terminated,
                gc_managed,
                allocator: value_allocator,
            } = &value.ty
            else {
                diagnostics.push(Diagnostic::error(
                    "@realloc expects a slice value as its second argument",
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            };
            if let Some(value_allocator) = value_allocator
                && *value_allocator != allocator
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@realloc({}, ...) does not match value allocated with `{}`",
                        allocator.display(),
                        value_allocator.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(length) = args.get(2) else {
                return (Type::Unknown, None, None);
            };
            if !gc_length_argument_valid(length) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@realloc length expects an integer value, got `{}`",
                        length.ty.display()
                    ),
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(length.const_value, Some(Value::Int(value)) if value < 0) {
                diagnostics.push(Diagnostic::error(
                    "@realloc length cannot be negative",
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Slice {
                    element: element.clone(),
                    zero_terminated: *zero_terminated,
                    gc_managed: *gc_managed,
                    allocator: Some(allocator),
                },
                None,
                None,
            )
        }
        ExprKind::Builtin(name) if name == "free" => {
            let Some(allocator) =
                builtin_allocator_argument("@free", callee.span, args, 2, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            if !matches!(allocator, AllocatorKind::C) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@free currently only supports `{}`",
                        AllocatorKind::C.display()
                    ),
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(value) = args.get(1) else {
                return (Type::Unknown, None, None);
            };
            if let Some(value_allocator) = value.ty.allocator_kind()
                && value_allocator != allocator
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@free({}, ...) does not match value allocated with `{}`",
                        allocator.display(),
                        value_allocator.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            if !matches!(value.ty, Type::Pointer { .. } | Type::Slice { .. }) {
                diagnostics.push(Diagnostic::error(
                    "@free expects a pointer or slice value",
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(name) if name == "extern" => {
            if args.len() != 3 {
                diagnostics.push(Diagnostic::error(
                    "@extern expects 3 arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(Value::Abi(abi)) = args[0].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects an `Abi` as its first argument",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            };
            let ExprKind::String(symbol) = &args[1].kind else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects a string literal as its second argument",
                    Some(args[1].span),
                ));
                return (Type::Unknown, None, None);
            };
            let Some(Value::Type(ty)) = args[2].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects a proc type as its third argument",
                    Some(args[2].span),
                ));
                return (Type::Unknown, None, None);
            };
            let Type::Proc { .. } = ty else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects a proc type as its third argument",
                    Some(args[2].span),
                ));
                return (Type::Unknown, None, None);
            };
            (
                ty.clone(),
                Some(Value::ExternProc {
                    abi: *abi,
                    symbol: symbol.clone(),
                    ty: ty.clone(),
                }),
                None,
            )
        }
        ExprKind::Builtin(name) if name == "This" => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@This expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let this_ty = heads.iter().find_map(|head| match head {
                DeclHead::Struct(item) if item.container_id == current_container_id => {
                    Some(Type::Aggregate(AggregateType {
                        decl_id: item.decl_id,
                        module_key: Some(item.canonical_path.module.clone()),
                        name: item.name.clone(),
                    }))
                }
                DeclHead::Const(_) => None,
                _ => None,
            });
            match this_ty {
                Some(ty) => (Type::Type, Some(Value::Type(ty)), None),
                None if current_container_id == ContainerId(0) => (
                    Type::Type,
                    Some(Value::Type(Type::Module(CanonicalPath::new(
                        current_module.clone(),
                    )))),
                    None,
                ),
                None => {
                    diagnostics.push(Diagnostic::error(
                        "`@This()` is only valid inside a type container",
                        Some(callee.span),
                    ));
                    (Type::Unknown, None, None)
                }
            }
        }
        ExprKind::Builtin(name) if name == "import" => {
            let Some(arg) = args.first() else {
                diagnostics.push(Diagnostic::error(
                    "@import expects one string argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            };
            let ExprKind::String(target) = &arg.kind else {
                diagnostics.push(Diagnostic::error(
                    "@import expects a string literal",
                    Some(arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            let Some(module_key) =
                resolve_import_target(current_module, target, arg.span, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let canonical_path = CanonicalPath::new(module_key);
            (
                Type::Module(canonical_path.clone()),
                Some(Value::Type(Type::Module(canonical_path.clone()))),
                Some(Arc::new(ResolvedName {
                    name: target.clone(),
                    definition_module: canonical_path.module.clone(),
                    definition_span: arg.span,
                    kind: ResolvedKind::ContainerMember,
                    canonical_path: Some(canonical_path),
                })),
            )
        }
        _ => (Type::Unknown, None, None),
    }
}

fn builtin_allocator_argument(
    builtin_name: &str,
    builtin_span: Span,
    args: &[Expr],
    expected_len: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<AllocatorKind> {
    if args.len() != expected_len {
        diagnostics.push(Diagnostic::error(
            format!("{builtin_name} expects {expected_len} arguments"),
            Some(builtin_span),
        ));
        return None;
    }
    let arg = &args[0];
    let Some(Value::Allocator(allocator)) = arg.const_value.as_ref() else {
        diagnostics.push(Diagnostic::error(
            format!("{builtin_name} expects an `Allocator` as its first argument"),
            Some(arg.span),
        ));
        return None;
    };
    Some(*allocator)
}

fn allocator_kind_for_member(name: &str) -> Option<AllocatorKind> {
    match name {
        "c_alloc" => Some(AllocatorKind::C),
        "arena_alloc" => Some(AllocatorKind::Arena),
        "gc_alloc" => Some(AllocatorKind::Gc),
        "stack" => Some(AllocatorKind::Stack),
        _ => None,
    }
}

fn abi_kind_for_member(name: &str) -> Option<AbiKind> {
    match name {
        "c" => Some(AbiKind::C),
        _ => None,
    }
}

fn extern_proc_type(callee: &Expr) -> Option<&Type> {
    match callee.const_value.as_ref() {
        Some(Value::ExternProc { ty, .. }) => Some(ty),
        _ => None,
    }
}

fn gc_allocatable_type(ty: &Type) -> bool {
    !is_compile_time_only_type(ty) && !matches!(ty, Type::Unknown)
}

fn type_contains_allocator(ty: &Type, allocator: AllocatorKind) -> bool {
    match ty {
        Type::Slice {
            element,
            allocator: Some(found),
            ..
        } => *found == allocator || type_contains_allocator(element, allocator),
        Type::ManyPointer {
            element,
            allocator: Some(found),
            ..
        } => *found == allocator || type_contains_allocator(element, allocator),
        Type::Slice { element, .. }
        | Type::ManyPointer { element, .. }
        | Type::Option(element) => {
            type_contains_allocator(element, allocator)
        }
        Type::Pointer {
            pointee,
            allocator: Some(found),
            ..
        } => *found == allocator || type_contains_allocator(pointee, allocator),
        Type::Pointer { pointee, .. } => type_contains_allocator(pointee, allocator),
        Type::ErrorUnion { error, payload } => {
            type_contains_allocator(error, allocator) || type_contains_allocator(payload, allocator)
        }
        Type::Proc {
            params,
            return_type,
            ..
        } => {
            params.iter().any(|param| type_contains_allocator(&param.ty, allocator))
                || type_contains_allocator(return_type, allocator)
        }
        _ => false,
    }
}

fn gc_length_argument_valid(expr: &Expr) -> bool {
    matches!(
        expr.ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Isize
            | Type::Usize
            | Type::ConstInt
            | Type::Unknown
    )
}

fn resolve_direct_call(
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

fn find_called_proc_head<'a>(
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

fn find_method_proc_head<'a>(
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
