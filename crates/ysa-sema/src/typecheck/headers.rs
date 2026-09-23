use super::type_lowering::{lower_type_in_scope, resolve_type_in_scope_with_module};
use super::{
    ContainerId, DeclHead, DeclId, DeclTable, ModuleId, ModuleKey, ModuleRegistry, ParamMode,
    ProcHead, ProtocolConstraint, Type, Value, collect_decl_table, current_module_key, syntax,
};

fn classify_runtime_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime {
        ParamMode::Comptime
    } else {
        match ty {
            Type::Type | Type::Abi | Type::Link | Type::LinkSet => ParamMode::Comptime,
            _ => ParamMode::Runtime,
        }
    }
}

pub(super) fn resolve_proc_head_types(
    head: &ProcHead,
    current_container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let local_module = current_module_key(heads);
    resolve_proc_head_types_with_module(
        head,
        current_container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    )
}

pub(super) fn resolve_proc_head_types_with_module(
    head: &ProcHead,
    current_container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let mut resolved = head.clone();
    for param in &mut resolved.params {
        resolve_protocol_constraints(
            &mut param.constraints,
            current_container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        );
        resolve_type_in_scope_with_module(
            &mut param.binding.ty,
            current_container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        );
        param.mode = classify_runtime_param_mode(resolved.comptime, &param.binding.ty);
    }
    resolve_type_in_scope_with_module(
        &mut resolved.return_type,
        current_container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    );
    resolved
}

fn resolve_protocol_constraints(
    constraints: &mut [ProtocolConstraint],
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) {
    for constraint in constraints {
        if constraint.protocol_decl_id.is_some() {
            continue;
        }
        let Some((module_key, decl_id)) = resolve_protocol_path(
            &constraint.protocol_name,
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        ) else {
            continue;
        };
        constraint.protocol_module_key = Some(module_key);
        constraint.protocol_decl_id = Some(decl_id);
    }
}

fn resolve_protocol_path(
    name: &str,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<(ModuleKey, DeclId)> {
    let segments = name.split('.').collect::<Vec<_>>();
    let first = *segments.first()?;
    let mut decl = decl_table.resolve_in_scope(container_id, first)?;
    let mut owner_module = local_module.clone();
    let mut current_ty = decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| decl.ty.clone());
    for segment in &segments[1..] {
        let module = match &current_ty {
            Type::Module(path) => module_registry.get(path)?,
            _ => return None,
        };
        decl = module.decls.resolve_member(ContainerId(0), segment)?;
        owner_module = decl.canonical_path.module.clone();
        current_ty = decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| decl.ty.clone());
    }
    let is_protocol = if &owner_module == local_module {
        heads.iter().any(
            |head| matches!(head, DeclHead::Protocol(protocol) if protocol.decl_id == decl.decl_id),
        )
    } else {
        module_registry
            .get_by_module_key(&owner_module)
            .and_then(|module| module.protocol_heads.get(decl.decl_id))
            .is_some()
    };
    is_protocol.then_some((owner_module, decl.decl_id))
}

/// Public resolve proc head syntax types semantic operation.
#[must_use]
pub fn resolve_proc_head_syntax_types(
    proc_syntax: &syntax::ProcSyntax,
    head: &ProcHead,
    heads: &[DeclHead],
    module_id: ModuleId,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let decl_table = collect_decl_table(heads, module_id);
    let mut resolved = head.clone();
    let specialized = head.params.len() < proc_syntax.params.len();
    let param_syntaxes = proc_syntax.params.iter().filter(|param_syntax| {
        !specialized
            || lower_type_in_scope(
                &param_syntax.ty,
                head.container_id,
                heads,
                &decl_table,
                module_registry,
            ) != Type::Type
    });
    resolved.params = param_syntaxes
        .zip(head.params.iter())
        .map(|(param_syntax, param_head)| {
            let mut param = param_head.clone();
            param.binding.ty = lower_type_in_scope(
                &param_syntax.ty,
                head.container_id,
                heads,
                &decl_table,
                module_registry,
            );
            param.mode = classify_runtime_param_mode(resolved.comptime, &param.binding.ty);
            param
        })
        .collect();
    if let Some(return_type) = &proc_syntax.return_type {
        resolved.return_type = lower_type_in_scope(
            return_type,
            head.container_id,
            heads,
            &decl_table,
            module_registry,
        );
    }
    resolved
}
