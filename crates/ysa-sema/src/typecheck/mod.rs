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

use crate::type_contains_allocator as module_type_contains_allocator;

#[derive(Clone, Debug)]
struct BindingInfo {
    ty: Type,
    reassignable: bool,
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

#[derive(Clone, Copy)]
struct BodyAnalysisCtx<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    heads: &'a [&'a DeclHead],
    module_registry: &'a ModuleRegistry,
    return_type: &'a Type,
    give_type: Option<&'a Type>,
    loop_depth: usize,
    current_container_id: ContainerId,
    current_proc_decl_id: DeclId,
    runtime_lowerable: bool,
}

struct ConstAnalysisResult {
    decl: ConstDecl,
    diagnostics: Vec<Diagnostic>,
}

mod block;
mod builtins;
mod calls;
mod expr;
mod patterns;
mod place;
mod resolution;
mod scope;
mod type_refs;
mod types;

pub use self::types::format_type_syntax;
use self::{builtins::*, patterns::*, resolution::*, scope::*, type_refs::*, types::*};
pub(crate) use self::{scope::syntax_expr_span, types::lower_type};

fn classify_runtime_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime {
        ParamMode::Comptime
    } else {
        match ty {
            Type::Type
            | Type::Abi
            | Type::Target
            | Type::TargetKind
            | Type::TargetArch
            | Type::TargetOs
            | Type::Link
            | Type::LinkSet
            | Type::Proc { .. } => ParamMode::Comptime,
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
            mutable,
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
            mutable: *mutable,
            gc_managed: allocator
                .as_ref()
                .and_then(|expr| {
                    allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)
                })
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator.as_ref().and_then(|expr| {
                allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)
            }),
        },
        syntax::TypeSyntax::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Type::UnknownArray {
            element: Arc::new(lower_type_in_scope(
                element,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: allocator
                .as_ref()
                .and_then(|expr| {
                    allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)
                })
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator.as_ref().and_then(|expr| {
                allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)
            }),
        },
        syntax::TypeSyntax::FixedArray { element, len, .. } => Type::FixedArray {
            element: Arc::new(lower_type_in_scope(
                element,
                container_id,
                heads,
                decl_table,
                module_registry,
            )),
            len: *len,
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
                .and_then(|expr| {
                    allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)
                })
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator.as_ref().and_then(|expr| {
                allocator_kind_from_type_expr_in_scope(Some(expr), container_id, decl_table)
            }),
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
        "conforms" => Type::Type,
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
        "conforms" => Type::Type,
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
        attach_aggregate_module_if_missing(&mut current_ty, &current_module);
    }

    current_ty
}

fn attach_aggregate_module_if_missing(ty: &mut Type, module_key: &ModuleKey) {
    match ty {
        Type::Aggregate(aggregate) if aggregate.module_key.is_none() => {
            aggregate.module_key = Some(module_key.clone());
        }
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element) => {
            attach_aggregate_module_if_missing(Arc::make_mut(element), module_key);
        }
        Type::ErrorUnion { error, payload } => {
            attach_aggregate_module_if_missing(Arc::make_mut(error), module_key);
            attach_aggregate_module_if_missing(Arc::make_mut(payload), module_key);
        }
        Type::Pointer { pointee, .. } => {
            attach_aggregate_module_if_missing(Arc::make_mut(pointee), module_key);
        }
        Type::Proc {
            params,
            return_type,
        } => {
            for param in params {
                attach_aggregate_module_if_missing(&mut param.ty, module_key);
            }
            attach_aggregate_module_if_missing(Arc::make_mut(return_type), module_key);
        }
        _ => {}
    }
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
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element) => {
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
            if let Some(segments) = split_top_level_qualified_name(&aggregate.name) {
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
                if !matches!(replacement, Type::Unknown) {
                    *ty = replacement;
                    return;
                }
            }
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
                attach_aggregate_module_if_missing(&mut replacement, &decl.canonical_path.module);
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
    normalize_block_types(
        &mut proc.body,
        proc.container_id,
        heads,
        decl_table,
        module_registry,
    );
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
            Stmt::Defer(block) => {
                normalize_block_types(block, container_id, heads, decl_table, module_registry);
            }
            Stmt::Give { value, .. } | Stmt::Expr(value) => {
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
            }
            Stmt::Return { value, .. } => {
                if let Some(value) = value {
                    normalize_expr_types(value, container_id, heads, decl_table, module_registry);
                }
            }
            Stmt::Break { .. } | Stmt::Continue { .. } => {}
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
        ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                normalize_expr_types(value, container_id, heads, decl_table, module_registry);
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
        ExprKind::SliceRange { base, start, end } => {
            normalize_expr_types(base, container_id, heads, decl_table, module_registry);
            normalize_expr_types(start, container_id, heads, decl_table, module_registry);
            if let Some(end) = end {
                normalize_expr_types(end, container_id, heads, decl_table, module_registry);
            }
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
        | ExprKind::Float(_)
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
            | syntax::ItemSyntax::Protocol(_)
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
            | syntax::ItemSyntax::Protocol(_)
            | syntax::ItemSyntax::Error(_) => {}
        }
    }
}

pub fn typecheck_elaborated_module(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    typecheck_elaborated_module_impl(syntax_module, elaborated, module_registry, true)
}

pub fn typecheck_elaborated_module_headers(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    typecheck_elaborated_module_impl(syntax_module, elaborated, module_registry, false)
}

fn typecheck_elaborated_module_impl(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
    analyze_proc_bodies: bool,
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
                .or_else(|| {
                    generated_const_syntaxes
                        .get(&const_head.canonical_path)
                        .copied()
                })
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
            DeclHead::Protocol(protocol) => {
                let mut protocol = protocol.clone();
                for method in &mut protocol.methods {
                    *method = resolve_proc_head_types(
                        method,
                        method.container_id,
                        &heads.iter().collect::<Vec<_>>(),
                        &decl_table,
                        module_registry,
                    );
                }
                DeclHead::Protocol(protocol)
            }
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
    diagnostics.extend(validate_protocol_constraints(&resolved_heads));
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
            DeclHead::Protocol(item) => decls.push(Decl::Protocol(item.clone())),
            DeclHead::Const(head) => {
                if let Some(decl) = typed_consts.remove(&head.decl_id) {
                    decls.push(Decl::Const(decl));
                }
            }
            DeclHead::Proc(head) => {
                if !analyze_proc_bodies {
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
                    normalize_proc_body_types(&mut proc, &head_refs, &decl_table, module_registry);
                    decls.push(Decl::Proc(proc));
                    continue;
                }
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
                    normalize_proc_body_types(&mut proc, &head_refs, &decl_table, module_registry);
                    decls.push(Decl::Proc(proc));
                    continue;
                };
                if !head.comptime
                    && head
                        .params
                        .iter()
                        .any(|param| param.mode == ParamMode::Comptime)
                {
                    decls.push(Decl::Proc(ProcDecl {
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
                    }));
                    continue;
                }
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

fn validate_protocol_constraints(heads: &[DeclHead]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for head in heads {
        match head {
            DeclHead::Protocol(protocol) => {
                for method in &protocol.methods {
                    validate_protocol_constraints_for_proc(method, &mut diagnostics);
                }
            }
            DeclHead::Proc(proc) => validate_protocol_constraints_for_proc(proc, &mut diagnostics),
            DeclHead::Struct(_) | DeclHead::Const(_) => {}
        }
    }
    diagnostics
}

fn validate_protocol_constraints_for_proc(proc: &ProcHead, diagnostics: &mut Vec<Diagnostic>) {
    for param in &proc.params {
        for constraint in &param.constraints {
            if param.binding.ty != Type::Type {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "`@conforms({})` can only be used as a `type` parameter",
                        constraint.protocol_name
                    ),
                    Some(param.binding.definition_span),
                ));
            }
            if constraint.protocol_decl_id.is_none() {
                diagnostics.push(Diagnostic::error(
                    format!("unknown protocol `{}`", constraint.protocol_name),
                    Some(constraint.protocol_span),
                ));
            }
        }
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
                reassignable: param.binding.mutable,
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
            loop_depth: 0,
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
    let mut value = analyzer.analyze_expr(
        &item.value,
        struct_table,
        decl_table,
        heads,
        module_registry,
        head.container_id,
        head.decl_id,
        &mut env,
    );
    if value.const_value.is_none() {
        if let Some(mut ty) = lower_type_expr_argument(
            &item.value,
            head.container_id,
            heads,
            decl_table,
            module_registry,
        ) {
            resolve_type_in_scope(
                &mut ty,
                head.container_id,
                heads,
                decl_table,
                module_registry,
            );
            value.ty = Type::Type;
            value.const_value = Some(Value::Type(ty));
        }
    }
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
            ty: match value.ty {
                Type::ConstFloat => Type::F64,
                _ => value.ty.clone(),
            },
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
    collect_type_references_with_heads(module, struct_table, heads.iter())
}

pub fn collect_type_references_with_heads<'a>(
    module: &syntax::ModuleSyntax,
    struct_table: &StructTable,
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> Vec<TypeReference> {
    let heads = heads.into_iter().collect::<Vec<_>>();
    let decl_table = collect_decl_table(heads.iter().copied());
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
            syntax::ItemSyntax::Protocol(item) => {
                let nested_container_id = decl_table
                    .resolve_member(current_container_id, &item.name)
                    .map(|decl| decl.container_id)
                    .unwrap_or(current_container_id);
                for method in &item.methods {
                    collect_type_references_from_proc_signature(
                        method,
                        struct_table,
                        decl_table,
                        nested_container_id,
                        refs,
                    );
                }
            }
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
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Protocol(item)) => {
                let nested_container_id = decl_table
                    .resolve_member(current_container_id, &item.name)
                    .map(|decl| decl.container_id)
                    .unwrap_or(current_container_id);
                for method in &item.methods {
                    collect_type_references_from_proc_signature(
                        method,
                        struct_table,
                        decl_table,
                        nested_container_id,
                        refs,
                    );
                }
            }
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

fn collect_type_references_from_proc_signature(
    item: &syntax::ProcSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for param in &item.params {
        if let Some(reference) =
            resolve_type_reference(&param.ty, struct_table, decl_table, current_container_id)
        {
            refs.push(reference);
        }
    }
    if let Some(return_type) = &item.return_type
        && let Some(reference) =
            resolve_type_reference(return_type, struct_table, decl_table, current_container_id)
    {
        refs.push(reference);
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
        let mut ty = lower_type_expr_argument(
            expr,
            current_container_id,
            heads,
            decl_table,
            module_registry,
        )?;
        resolve_type_in_scope(
            &mut ty,
            current_container_id,
            heads,
            decl_table,
            module_registry,
        );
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
