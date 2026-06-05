use ysa_diagnostics::Span;
use ysa_syntax as syntax;

use crate::{
    CanonicalPath, DeclId, InstantiationKey, ParamMode, ProcHead, Provenance, RegistrationRequest,
    Type, instantiate_proc_syntax_with_type_args, specialization_key_for_type,
    substitute_type_args,
};

pub fn specialization_key_from_type_args(type_args: &[(String, Type)]) -> String {
    let mut key = String::new();
    for (index, (_, ty)) in type_args.iter().enumerate() {
        if index > 0 {
            key.push(',');
        }
        key.push_str(&specialization_key_for_type(ty));
    }
    key
}

pub fn instantiate_proc_head_with_type_args(
    head: &ProcHead,
    canonical_path: CanonicalPath,
    type_args: &[(String, Type)],
) -> ProcHead {
    ProcHead {
        decl_id: head.decl_id,
        container_id: head.container_id,
        canonical_path,
        name: head.name.clone(),
        definition_span: head.definition_span,
        note: head.note.clone(),
        comptime: false,
        params: head
            .params
            .iter()
            .filter(|param| param.mode == ParamMode::Runtime)
            .map(|param| {
                let mut param = param.clone();
                param.binding.ty = substitute_type_args(&param.binding.ty, type_args);
                param
            })
            .collect(),
        return_type: substitute_type_args(&head.return_type, type_args),
    }
}

pub fn specialization_registration_request(
    source_head: &ProcHead,
    source_syntax: &syntax::ProcSyntax,
    type_args: Vec<(String, Type)>,
    decl_id: DeclId,
    call_span: Span,
) -> RegistrationRequest {
    let specialization_key = specialization_key_from_type_args(&type_args);
    let instantiated_path = source_head
        .canonical_path
        .with_instantiation(specialization_key.clone());
    let mut head = instantiate_proc_head_with_type_args(source_head, instantiated_path, &type_args);
    head.decl_id = decl_id;
    let syntax =
        instantiate_proc_syntax_with_type_args(source_syntax, source_head, &type_args, call_span);
    RegistrationRequest::Specialization {
        source: source_head.canonical_path.clone(),
        head,
        syntax,
        type_args,
        provenance: Provenance {
            origin_module_key: source_head.canonical_path.module.clone(),
            origin_span: call_span,
            origin_decl_id: Some(source_head.decl_id),
            origin_container_id: Some(source_head.container_id),
            instantiation_key: Some(InstantiationKey(specialization_key)),
        },
    }
}
