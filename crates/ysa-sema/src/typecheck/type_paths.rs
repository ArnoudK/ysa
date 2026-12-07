use super::{
    AggregateType, Arc, CanonicalPath, ContainerId, DeclId, DeclInfo, DeclTable, HashSet,
    ModuleKey, ModuleRegistry, Type, Value, format_comptime_arg_syntax, syntax,
};

pub(super) fn expr_type_path_segments(
    expr: &syntax::ExprSyntax,
) -> Option<Vec<syntax::NameExprSyntax>> {
    let mut current = expr;
    let mut segments = Vec::new();
    loop {
        match current {
            syntax::ExprSyntax::Name(name) => {
                segments.push(name.clone());
                segments.reverse();
                return Some(segments);
            }
            syntax::ExprSyntax::Field(base, field) => {
                segments.push(field.clone());
                current = base;
            }
            _ => return None,
        }
    }
}

pub(super) fn resolve_type_call_display(
    callee: &[syntax::NameExprSyntax],
    args: &[syntax::ExprSyntax],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> String {
    let name = resolve_proc_canonical_path_from_segments(
        callee,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )
    .map_or_else(
        || display_name_segments(callee),
        |path| crate::generated_names::factory_name(&path),
    );
    crate::generated_names::call_name(&name, args.iter().map(format_comptime_arg_syntax))
}

pub(super) trait TypePathSegment {
    fn name(&self) -> &str;
}

impl TypePathSegment for syntax::NameExprSyntax {
    fn name(&self) -> &str {
        &self.name
    }
}

impl TypePathSegment for String {
    fn name(&self) -> &str {
        self
    }
}

pub(super) fn display_name_segments(segments: &[syntax::NameExprSyntax]) -> String {
    display_type_path_segments(segments)
}

fn display_type_path_segments<S: TypePathSegment>(segments: &[S]) -> String {
    let mut display = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            display.push('.');
        }
        display.push_str(segment.name());
    }
    display
}

pub(super) fn resolve_proc_canonical_path_from_segments<S: TypePathSegment>(
    segments: &[S],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<CanonicalPath> {
    let first = segments.first()?;
    let mut member_decl = decl_table.resolve_in_scope(container_id, first.name())?;
    if segments.len() == 1 {
        return Some(proc_canonical_path(member_decl));
    }

    let mut current_ty = member_decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| member_decl.ty.clone());
    for segment in &segments[1..] {
        member_decl = match &current_ty {
            Type::Module(path) => module_registry
                .get(path)
                .and_then(|module| module.decls.resolve_member(ContainerId(0), segment.name())),
            Type::Aggregate(aggregate) => {
                let module_key = aggregate.module_key.as_ref()?;
                let lookup = if module_key == local_module {
                    Some(decl_table)
                } else {
                    module_registry
                        .get_by_module_key(module_key)
                        .map(|module| &module.decls)
                };
                lookup.and_then(|lookup| {
                    lookup
                        .get_by_id(aggregate.decl_id)
                        .and_then(|decl| lookup.resolve_member(decl.container_id, segment.name()))
                })
            }
            _ => None,
        }?;

        current_ty = member_decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| member_decl.ty.clone());
    }

    Some(proc_canonical_path(member_decl))
}

fn proc_canonical_path(decl: &DeclInfo) -> CanonicalPath {
    match decl.const_value.as_ref() {
        Some(Value::ProcRef { canonical_path, .. }) => canonical_path.clone(),
        _ => decl.canonical_path.clone(),
    }
}

pub(super) fn lower_qualified_type_path<S: TypePathSegment>(
    segments: &[S],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Type {
    let Some(first) = segments.first() else {
        return Type::Unknown;
    };
    let Some(base_decl) = decl_table.resolve_in_scope(container_id, first.name()) else {
        return Type::Aggregate(AggregateType::unresolved(display_type_path_segments(
            segments,
        )));
    };

    let mut current_ty = match base_decl.const_value.as_ref() {
        Some(Value::Type(ty)) => ty.clone(),
        _ => base_decl.ty.clone(),
    };
    for segment in &segments[1..] {
        let member_decl = match &current_ty {
            Type::Module(path) => module_registry
                .get(path)
                .and_then(|module| module.decls.resolve_member(ContainerId(0), segment.name())),
            Type::Aggregate(aggregate) => {
                let Some(module_key) = aggregate.module_key.as_ref() else {
                    return Type::Unknown;
                };
                let lookup = if module_key == local_module {
                    Some(decl_table)
                } else {
                    module_registry
                        .get_by_module_key(module_key)
                        .map(|module| &module.decls)
                };
                lookup.and_then(|lookup| {
                    lookup
                        .get_by_id(aggregate.decl_id)
                        .and_then(|decl| lookup.resolve_member(decl.container_id, segment.name()))
                })
            }
            _ => None,
        };
        let Some(member_decl) = member_decl else {
            return Type::Unknown;
        };
        current_ty = match member_decl.const_value.as_ref() {
            Some(Value::Type(ty)) => ty.clone(),
            _ => member_decl.ty.clone(),
        };
    }

    current_ty
}

pub(super) fn resolve_type_aliases(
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
        Type::Atomic(inner) => {
            resolve_type_aliases(
                Arc::make_mut(inner),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Proc {
            params,
            return_type,
            ..
        } => {
            for param in Arc::make_mut(params) {
                resolve_type_aliases(
                    &mut param.ty,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                    visiting,
                );
            }
            resolve_type_aliases(
                Arc::make_mut(return_type),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Aggregate(aggregate) if !aggregate.is_resolved() => {
            resolve_aggregate_alias(
                ty,
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        _ => {}
    }
}

fn resolve_aggregate_alias(
    ty: &mut Type,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
    visiting: &mut HashSet<DeclId>,
) {
    let original = ty.clone();
    let Type::Aggregate(aggregate) = ty else {
        return;
    };
    if decl_table
        .resolve_in_scope(container_id, &aggregate.name)
        .is_none()
        && let Some(segments) = split_top_level_qualified_name(&aggregate.name)
    {
        let mut replacement = lower_qualified_type_path(
            &segments,
            container_id,
            decl_table,
            local_module,
            module_registry,
        );
        if replacement == original {
            return;
        }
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
        aggregate.name = canonical_name.into();
    }
    let decl = decl_table.resolve_in_scope(container_id, &aggregate.name);
    if decl.is_none()
        && let Some(segments) = split_top_level_qualified_name(&aggregate.name)
    {
        let mut replacement = lower_qualified_type_path(
            &segments,
            container_id,
            decl_table,
            local_module,
            module_registry,
        );
        if replacement == original {
            return;
        }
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
    let Some(decl) = decl else { return };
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

fn canonicalize_unresolved_type_call_name(
    name: &str,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<String> {
    let (callee, args) = crate::generated_names::call_parts(name)?;
    let segments = callee.split('.').map(String::from).collect::<Vec<_>>();
    let canonical = resolve_proc_canonical_path_from_segments(
        &segments,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )?;
    Some(format!(
        "{}({args})",
        crate::generated_names::factory_name(&canonical)
    ))
}

pub(super) fn resolve_type_call_alias(
    display: &str,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    let decl = decl_table.resolve_in_scope(container_id, display)?;
    let mut resolved = match decl.const_value.as_ref() {
        Some(Value::Type(ty)) => ty.clone(),
        _ => match &decl.ty {
            Type::Aggregate(aggregate) => Type::Aggregate(aggregate.clone()),
            _ => return None,
        },
    };
    let mut visiting = HashSet::new();
    resolve_type_aliases(
        &mut resolved,
        container_id,
        decl_table,
        local_module,
        module_registry,
        &mut visiting,
    );
    Some(resolved)
}

fn split_top_level_qualified_name(name: &str) -> Option<Vec<String>> {
    let mut depth = 0usize;
    let mut current = String::new();
    let mut segments = Vec::new();
    let mut saw_separator = false;
    let mut quoted = false;
    let mut escaped = false;

    for ch in name.chars() {
        if quoted {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => {
                quoted = true;
                current.push(ch);
            }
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

    if current.is_empty() || quoted {
        return None;
    }
    segments.push(current);
    saw_separator.then_some(segments)
}

#[cfg(test)]
mod tests {
    use super::split_top_level_qualified_name;

    #[test]
    fn qualified_type_calls_ignore_quoted_module_paths() {
        assert_eq!(
            split_top_level_qualified_name(r#"source:"src/a.b.ysa"::Factory(i32)"#),
            None
        );
        assert_eq!(
            split_top_level_qualified_name(r#"source:"src/a.b.ysa"::Factory("x.y").Nested"#),
            Some(vec![
                r#"source:"src/a.b.ysa"::Factory("x.y")"#.into(),
                "Nested".into()
            ])
        );
    }
}
