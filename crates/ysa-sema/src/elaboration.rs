use ysa_diagnostics::Diagnostic;

use crate::*;

pub fn elaborate_declared_module_with_requests(
    module: &DeclaredModule,
    requests: Vec<RegistrationRequest>,
) -> ElaborationResult {
    let mut elaborated = ElaboratedModule {
        module_id: module.module_id,
        module_key: module.module_key.clone(),
        canonical_path: module.canonical_path.clone(),
        root_container: module.root_container,
        package: module.package.clone(),
        containers: module.containers.clone(),
        source_heads: module.source_heads.clone(),
        generated_decls: Vec::new(),
        generated_containers: Vec::new(),
    };
    let mut diagnostics = Vec::new();

    for request in requests.iter().cloned() {
        apply_registration_request(&mut elaborated, request, &mut diagnostics);
    }
    ElaborationResult {
        module: elaborated,
        requests,
        diagnostics,
    }
}

pub fn elaborated_containers(module: &ElaboratedModule) -> Vec<Container> {
    let mut containers = module.containers.clone();
    containers.extend(
        module
            .generated_containers
            .iter()
            .map(|container| container.container.clone()),
    );
    containers
}

pub fn register_generated_decl(
    module: &mut ElaboratedModule,
    head: DeclHead,
    syntax: Option<GeneratedDeclSyntax>,
    provenance: Provenance,
) {
    let (decl_id, canonical_path) = match &head {
        DeclHead::Struct(item) => (item.decl_id, item.canonical_path.clone()),
        DeclHead::Protocol(item) => (item.decl_id, item.canonical_path.clone()),
        DeclHead::Const(item) => (item.decl_id, item.canonical_path.clone()),
        DeclHead::Proc(item) => (item.decl_id, item.canonical_path.clone()),
    };

    module.generated_decls.push(GeneratedDecl {
        decl_id,
        head,
        canonical_path,
        syntax,
        provenance,
    });

    let owner_container = match module
        .generated_decls
        .last()
        .expect("generated decl pushed")
        .head
    {
        DeclHead::Struct(ref item) => item.parent_container_id,
        DeclHead::Protocol(ref item) => item.parent_container_id,
        DeclHead::Const(ref item) => item.container_id,
        DeclHead::Proc(ref item) => item.container_id,
    };
    push_elaborated_container_member(module, owner_container, decl_id);
}

pub fn register_generated_container(
    module: &mut ElaboratedModule,
    container: Container,
    provenance: Provenance,
) {
    module.generated_containers.push(GeneratedContainer {
        container_id: container.container_id,
        canonical_path: container.canonical_path.clone(),
        container,
        provenance,
    });
}

pub(crate) fn next_generated_decl_id(module: &DeclaredModule) -> u32 {
    module
        .source_heads
        .iter()
        .map(|head| match head {
            DeclHead::Struct(item) => item.decl_id.0,
            DeclHead::Protocol(item) => item.decl_id.0,
            DeclHead::Const(item) => item.decl_id.0,
            DeclHead::Proc(item) => item.decl_id.0,
        })
        .max()
        .map(|id| id + 1)
        .unwrap_or(0)
}

pub(crate) fn next_generated_container_id(module: &DeclaredModule) -> u32 {
    module
        .containers
        .iter()
        .map(|container| container.container_id.0)
        .max()
        .map(|id| id + 1)
        .unwrap_or(0)
}

fn apply_registration_request(
    module: &mut ElaboratedModule,
    request: RegistrationRequest,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match request {
        RegistrationRequest::Struct {
            head,
            container,
            provenance,
        } => {
            if has_canonical_path_conflict(module, &head.canonical_path) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated declaration `{}` conflicts with an existing canonical path",
                        head.canonical_path.mangle()
                    ),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_container_id_conflict(module, container.container_id)
                || has_decl_id_conflict(module, head.decl_id)
            {
                diagnostics.push(Diagnostic::error(
                    "generated struct conflicts with an existing declaration or container id",
                    Some(provenance.origin_span),
                ));
                return;
            }
            register_generated_container(module, container, provenance.clone());
            register_generated_decl(module, DeclHead::Struct(head), None, provenance);
        }
        RegistrationRequest::Const {
            head,
            syntax,
            provenance,
        } => {
            if has_canonical_path_conflict(module, &head.canonical_path) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated declaration `{}` conflicts with an existing canonical path",
                        head.canonical_path.mangle()
                    ),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_decl_id_conflict(module, head.decl_id) {
                diagnostics.push(Diagnostic::error(
                    "generated const conflicts with an existing declaration id",
                    Some(provenance.origin_span),
                ));
                return;
            }
            register_generated_decl(
                module,
                DeclHead::Const(head),
                syntax.map(GeneratedDeclSyntax::Const),
                provenance,
            );
        }
        RegistrationRequest::Proc {
            head,
            syntax,
            provenance,
        } => {
            if has_canonical_path_conflict(module, &head.canonical_path) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated declaration `{}` conflicts with an existing canonical path",
                        head.canonical_path.mangle()
                    ),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_decl_id_conflict(module, head.decl_id) {
                diagnostics.push(Diagnostic::error(
                    "generated proc conflicts with an existing declaration id",
                    Some(provenance.origin_span),
                ));
                return;
            }
            register_generated_decl(
                module,
                DeclHead::Proc(head),
                syntax.map(GeneratedDeclSyntax::Proc),
                provenance,
            );
        }
        RegistrationRequest::Specialization {
            source,
            head,
            syntax,
            type_args,
            provenance,
        } => {
            let Some(instantiation_key) = provenance
                .instantiation_key
                .as_ref()
                .map(|key| key.0.as_str())
            else {
                diagnostics.push(Diagnostic::error(
                    "generated specialization is missing an instantiation key",
                    Some(provenance.origin_span),
                ));
                return;
            };
            let expected_path = source.with_instantiation(instantiation_key);
            if head.canonical_path != expected_path {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated specialization path `{}` does not match expected path `{}`",
                        head.canonical_path.mangle(),
                        expected_path.mangle()
                    ),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if head
                .params
                .iter()
                .any(|param| param.mode == ParamMode::Comptime)
            {
                diagnostics.push(Diagnostic::error(
                    "generated specialization cannot keep comptime-only parameters",
                    Some(provenance.origin_span),
                ));
                return;
            }
            if specialization_head_contains_type_args(&head, &type_args) {
                diagnostics.push(Diagnostic::error(
                    "generated specialization contains unsubstituted generic type parameters",
                    Some(provenance.origin_span),
                ));
                return;
            }
            if let Some(existing) = module
                .generated_decls
                .iter()
                .find(|decl| decl.canonical_path == head.canonical_path)
            {
                if existing.head == DeclHead::Proc(head) {
                    return;
                }
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated specialization `{}` conflicts with an existing generated declaration",
                        expected_path.mangle()
                    ),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_canonical_path_conflict(module, &head.canonical_path) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated specialization `{}` conflicts with an existing canonical path",
                        head.canonical_path.mangle()
                    ),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_decl_id_conflict(module, head.decl_id) {
                diagnostics.push(Diagnostic::error(
                    "generated specialization conflicts with an existing declaration id",
                    Some(provenance.origin_span),
                ));
                return;
            }
            register_generated_decl(
                module,
                DeclHead::Proc(head),
                Some(GeneratedDeclSyntax::Proc(syntax)),
                provenance,
            );
        }
        RegistrationRequest::ContainerMember {
            container_id,
            member_decl_id,
            provenance,
        } => {
            if !push_elaborated_container_member(module, container_id, member_decl_id) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "generated member target container `{}` does not exist",
                        container_id.0
                    ),
                    Some(provenance.origin_span),
                ));
            }
        }
    }
}

fn specialization_head_contains_type_args(head: &ProcHead, type_args: &[(String, Type)]) -> bool {
    head.params
        .iter()
        .any(|param| type_contains_type_args(&param.binding.ty, type_args))
        || type_contains_type_args(&head.return_type, type_args)
}

fn type_contains_type_args(ty: &Type, type_args: &[(String, Type)]) -> bool {
    match ty {
        Type::Aggregate(aggregate) if aggregate.module_key.is_none() => type_args
            .iter()
            .any(|(name, _)| name.as_str() == aggregate.name.as_ref()),
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => type_contains_type_args(element, type_args),
        Type::Pointer { pointee, .. } => type_contains_type_args(pointee, type_args),
        Type::Option(inner) => type_contains_type_args(inner, type_args),
        Type::ErrorUnion { error, payload } => {
            type_contains_type_args(error, type_args) || type_contains_type_args(payload, type_args)
        }
        Type::Proc {
            params,
            return_type,
        } => {
            params
                .iter()
                .any(|param| type_contains_type_args(&param.ty, type_args))
                || type_contains_type_args(return_type, type_args)
        }
        _ => false,
    }
}

fn has_canonical_path_conflict(module: &ElaboratedModule, path: &CanonicalPath) -> bool {
    module
        .source_heads
        .iter()
        .chain(module.generated_decls.iter().map(|decl| &decl.head))
        .any(|head| match head {
            DeclHead::Struct(item) => item.canonical_path == *path,
            DeclHead::Protocol(item) => item.canonical_path == *path,
            DeclHead::Const(item) => item.canonical_path == *path,
            DeclHead::Proc(item) => item.canonical_path == *path,
        })
}

fn has_decl_id_conflict(module: &ElaboratedModule, decl_id: DeclId) -> bool {
    module
        .source_heads
        .iter()
        .chain(module.generated_decls.iter().map(|decl| &decl.head))
        .any(|head| match head {
            DeclHead::Struct(item) => item.decl_id == decl_id,
            DeclHead::Protocol(item) => item.decl_id == decl_id,
            DeclHead::Const(item) => item.decl_id == decl_id,
            DeclHead::Proc(item) => item.decl_id == decl_id,
        })
}

fn has_container_id_conflict(module: &ElaboratedModule, container_id: ContainerId) -> bool {
    module
        .containers
        .iter()
        .any(|container| container.container_id == container_id)
        || module
            .generated_containers
            .iter()
            .any(|container| container.container_id == container_id)
}

fn push_elaborated_container_member(
    module: &mut ElaboratedModule,
    container_id: ContainerId,
    decl_id: DeclId,
) -> bool {
    if let Some(container) = module
        .containers
        .iter_mut()
        .find(|container| container.container_id == container_id)
    {
        if !container.members.contains(&decl_id) {
            container.members.push(decl_id);
        }
        return true;
    }

    if let Some(container) = module
        .generated_containers
        .iter_mut()
        .find(|container| container.container_id == container_id)
    {
        if !container.container.members.contains(&decl_id) {
            container.container.members.push(decl_id);
        }
        return true;
    }

    false
}
