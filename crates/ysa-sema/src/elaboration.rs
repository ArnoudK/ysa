use std::sync::Arc;

use ysa_diagnostics::Diagnostic;

use crate::{
    CanonicalPath, Container, ContainerId, DeclHead, DeclId, DeclaredModule, ElaboratedModule,
    ElaborationResult, GeneratedContainer, GeneratedDecl, GeneratedDeclSyntax, ParamMode, ProcHead,
    Provenance, RegistrationRequest, Type,
};

/// Public elaborate declared module with requests semantic operation.
pub fn elaborate_declared_module_with_requests(
    module: &DeclaredModule,
    requests: impl IntoIterator<Item = RegistrationRequest>,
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
        evaluated_consts: Vec::new(),
    };
    let mut diagnostics = Vec::new();

    for request in requests {
        apply_registration_request(&mut elaborated, request, &mut diagnostics);
    }
    ElaborationResult {
        module: elaborated,
        diagnostics,
    }
}

/// Public elaborated containers semantic operation.
#[must_use]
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

/// Registers a generated declaration and attaches it to its owner container.
pub fn register_generated_decl(
    module: &mut ElaboratedModule,
    head: DeclHead,
    syntax: Option<GeneratedDeclSyntax>,
    provenance: Provenance,
) {
    let (decl_id, canonical_path, owner_container) = match &head {
        DeclHead::Struct(item) => (
            item.decl_id,
            item.canonical_path.clone(),
            item.parent_container_id,
        ),
        DeclHead::Protocol(item) => (
            item.decl_id,
            item.canonical_path.clone(),
            item.parent_container_id,
        ),
        DeclHead::Const(item) => (item.decl_id, item.canonical_path.clone(), item.container_id),
        DeclHead::Proc(item) => (item.decl_id, item.canonical_path.clone(), item.container_id),
    };

    module.generated_decls.push(GeneratedDecl {
        decl_id,
        head,
        canonical_path,
        syntax,
        provenance,
    });

    push_elaborated_container_member(module, owner_container, decl_id);
}

/// Public register generated container semantic operation.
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
            DeclHead::Protocol(item) => item
                .methods
                .iter()
                .fold(item.decl_id.0, |id, method| id.max(method.decl_id.0)),
            DeclHead::Const(item) => item.decl_id.0,
            DeclHead::Proc(item) => item.decl_id.0,
        })
        .max()
        .map_or(0, |id| id + 1)
}

pub(crate) fn next_generated_container_id(module: &DeclaredModule) -> u32 {
    module
        .containers
        .iter()
        .map(|container| container.container_id.0)
        .max()
        .map_or(0, |id| id + 1)
}

fn apply_registration_request(
    module: &mut ElaboratedModule,
    request: RegistrationRequest,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match request {
        RegistrationRequest::EvaluatedConst(evaluated) => module.evaluated_consts.push(evaluated),
        RegistrationRequest::Struct {
            head,
            container,
            provenance,
        } => {
            if has_canonical_path_conflict(module, &head.canonical_path) {
                diagnostics.push(Diagnostic::generated_declaration_canonical_path_conflict(
                    head.canonical_path.mangle(),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_container_id_conflict(module, container.container_id)
                || has_decl_id_conflict(module, head.decl_id)
            {
                diagnostics.push(Diagnostic::generated_struct_id_conflict(Some(
                    provenance.origin_span,
                )));
                return;
            }
            register_generated_container(module, container, provenance.clone());
            register_generated_decl(module, DeclHead::Struct(Arc::new(head)), None, provenance);
        }
        RegistrationRequest::Const {
            head,
            syntax,
            provenance,
        } => {
            if has_canonical_path_conflict(module, &head.canonical_path) {
                diagnostics.push(Diagnostic::generated_declaration_canonical_path_conflict(
                    head.canonical_path.mangle(),
                    Some(provenance.origin_span),
                ));
                return;
            }
            if has_decl_id_conflict(module, head.decl_id) {
                diagnostics.push(Diagnostic::generated_const_decl_id_conflict(Some(
                    provenance.origin_span,
                )));
                return;
            }
            register_generated_decl(
                module,
                DeclHead::Const(Arc::new(head)),
                syntax.map(GeneratedDeclSyntax::Const),
                provenance,
            );
        }
        RegistrationRequest::Proc {
            head,
            syntax,
            provenance,
        } => apply_generated_proc_request(module, head, syntax, provenance, diagnostics),
        RegistrationRequest::Specialization {
            source,
            head,
            syntax,
            type_args,
            provenance,
        } => {
            apply_specialization_request(
                module,
                &source,
                head,
                syntax,
                &type_args,
                provenance,
                diagnostics,
            );
        }
        RegistrationRequest::ContainerMember {
            container_id,
            member_decl_id,
            provenance,
        } => {
            if !push_elaborated_container_member(module, container_id, member_decl_id) {
                diagnostics.push(Diagnostic::generated_member_target_container_missing(
                    container_id.0,
                    Some(provenance.origin_span),
                ));
            }
        }
    }
}

fn apply_generated_proc_request(
    module: &mut ElaboratedModule,
    head: ProcHead,
    syntax: Option<ysa_syntax::ProcSyntax>,
    provenance: Provenance,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if has_canonical_path_conflict(module, &head.canonical_path) {
        diagnostics.push(Diagnostic::generated_declaration_canonical_path_conflict(
            head.canonical_path.mangle(),
            Some(provenance.origin_span),
        ));
        return;
    }
    if has_decl_id_conflict(module, head.decl_id) {
        diagnostics.push(Diagnostic::generated_proc_decl_id_conflict(Some(
            provenance.origin_span,
        )));
        return;
    }
    register_generated_decl(
        module,
        DeclHead::Proc(Arc::new(head)),
        syntax.map(GeneratedDeclSyntax::Proc),
        provenance,
    );
}

fn apply_specialization_request(
    module: &mut ElaboratedModule,
    source: &CanonicalPath,
    head: ProcHead,
    syntax: ysa_syntax::ProcSyntax,
    type_args: &[(String, Type)],
    provenance: Provenance,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(instantiation_key) = provenance
        .instantiation_key
        .as_ref()
        .map(|key| key.0.as_str())
    else {
        diagnostics.push(
            Diagnostic::generated_specialization_missing_instantiation_key(Some(
                provenance.origin_span,
            )),
        );
        return;
    };
    let expected_path = source.with_instantiation(instantiation_key);
    if head.canonical_path != expected_path {
        diagnostics.push(Diagnostic::generated_specialization_path_mismatch(
            head.canonical_path.mangle(),
            expected_path.mangle(),
            Some(provenance.origin_span),
        ));
        return;
    }
    if head
        .params
        .iter()
        .any(|param| param.mode == ParamMode::Comptime)
    {
        diagnostics.push(Diagnostic::generated_specialization_has_comptime_params(
            Some(provenance.origin_span),
        ));
        return;
    }
    if specialization_head_contains_type_args(&head, type_args) {
        diagnostics.push(
            Diagnostic::generated_specialization_unsubstituted_type_params(Some(
                provenance.origin_span,
            )),
        );
        return;
    }
    if let Some(existing) = module
        .generated_decls
        .iter()
        .find(|decl| decl.head.decl_id() == head.decl_id)
    {
        if existing.head == DeclHead::Proc(Arc::new(head)) {
            return;
        }
        diagnostics.push(Diagnostic::generated_specialization_decl_conflict(
            expected_path.mangle(),
            Some(provenance.origin_span),
        ));
        return;
    }
    if has_canonical_path_conflict(module, &head.canonical_path) {
        diagnostics.push(
            Diagnostic::generated_specialization_canonical_path_conflict(
                head.canonical_path.mangle(),
                Some(provenance.origin_span),
            ),
        );
        return;
    }
    if has_decl_id_conflict(module, head.decl_id) {
        diagnostics.push(Diagnostic::generated_specialization_decl_id_conflict(Some(
            provenance.origin_span,
        )));
        return;
    }
    register_generated_decl(
        module,
        DeclHead::Proc(Arc::new(head)),
        Some(GeneratedDeclSyntax::Proc(syntax)),
        provenance,
    );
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
            ..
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
