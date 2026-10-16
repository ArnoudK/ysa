//! Publishing generated structs and module aliases from compile-time procedures.

use std::{
    path::{Component, Path},
    sync::Arc,
};
use ysa_syntax as syntax;

use super::{ComptimeCall, ComptimeInstantiation, ComptimeVm, VmEffect};
use crate::{
    AggregateType, CanonicalPath, Diagnostic, InstantiationKey, ModuleKey, RegistrationRequest,
    Type,
};

pub(super) fn module_alias_const_syntax(
    name: &str,
    module_path: &CanonicalPath,
    call: &ComptimeCall<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<syntax::ConstSyntax> {
    let import_target = match module_import_target(&call.declared.module_key, &module_path.module) {
        Ok(target) => target,
        Err(message) => {
            diagnostics.push(Diagnostic::compile_error(message, Some(call.call_span)));
            return None;
        }
    };
    Some(syntax::ConstSyntax {
        name: name.to_string(),
        name_span: call.call_span,
        note: None,
        value: syntax::ExprSyntax::Call(
            Box::new(syntax::ExprSyntax::Builtin(syntax::BuiltinExprSyntax {
                name: "import".to_string(),
                kind: syntax::BuiltinKind::Import,
                span: call.call_span,
            })),
            vec![syntax::ExprSyntax::String(import_target, call.call_span)],
            call.call_span,
        ),
    })
}

fn module_import_target(current: &ModuleKey, target: &ModuleKey) -> Result<String, String> {
    match (current, target) {
        (_, ModuleKey::Builtin(name)) if name.as_ref() == "builtin:builtin" => {
            Ok("builtin".to_string())
        }
        (ModuleKey::SourcePath(current), ModuleKey::SourcePath(target)) => {
            Ok(relative_source_import(current.as_ref(), target.as_ref()))
        }
        (current, target) => Err(format!(
            "cannot generate a module alias import from `{}` to `{}`",
            current.display(),
            target.display()
        )),
    }
}

fn relative_source_import(current: &str, target: &str) -> String {
    let current_dir = Path::new(current).parent().unwrap_or_else(|| Path::new(""));
    let target_path = Path::new(target);
    let current_components = normalized_path_components(current_dir);
    let target_components = normalized_path_components(target_path);
    let shared = current_components
        .iter()
        .zip(target_components.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts = Vec::new();
    parts.extend(std::iter::repeat_n(
        "..".to_string(),
        current_components.len().saturating_sub(shared),
    ));
    parts.extend(target_components[shared..].iter().cloned());
    assert!(
        !parts.is_empty(),
        "module alias import target `{target}` resolves to current directory"
    );
    let joined = parts.join("/");
    if joined.starts_with('.') {
        joined
    } else {
        format!("./{joined}")
    }
}

fn normalized_path_components(path: &Path) -> Vec<String> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                components.pop();
            }
            Component::Normal(part) => components.push(part.to_string_lossy().into_owned()),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    components
}

pub(super) fn rewrite_exported_local_struct(
    effects: &mut [VmEffect],
    vm: &mut ComptimeVm<'_, '_>,
    aggregate: &AggregateType,
    public_name: &str,
    public_canonical_path: &CanonicalPath,
) {
    let Some(module_key) = aggregate.module_key.as_ref() else {
        return;
    };
    let Some(instantiation) = vm
        .seen_instantiations
        .find_by_identity(module_key, aggregate.decl_id)
    else {
        return;
    };
    let decl_id = instantiation.decl_id;
    let container_id = instantiation.container_id;
    let public_ty = Type::Aggregate(AggregateType {
        decl_id,
        module_key: Some(public_canonical_path.module.clone()),
        generated_identity: aggregate.generated_identity.clone(),
        name: public_name.into(),
    });
    let original_ty = Type::Aggregate(aggregate.clone());
    for effect in effects.iter_mut() {
        let VmEffect::Register(request) = effect;
        match request {
            RegistrationRequest::Struct {
                head, container, ..
            } if head.decl_id == decl_id => {
                head.name = public_name.into();
                head.canonical_path = public_canonical_path.clone();
                for field in &mut head.fields {
                    rewrite_type_aggregate_name(&mut field.ty, &original_ty, &public_ty);
                }
                container.name = Some(public_name.to_string());
                container.canonical_path = public_canonical_path.clone();
                vm.seen_instantiations.record_struct(head);
            }
            RegistrationRequest::Proc { head, .. } if head.container_id == container_id => {
                head.canonical_path = public_canonical_path.child(&head.name);
                for param in &mut head.params {
                    rewrite_type_aggregate_name(&mut param.binding.ty, &original_ty, &public_ty);
                }
                rewrite_type_aggregate_name(&mut head.return_type, &original_ty, &public_ty);
            }
            RegistrationRequest::Const { head, .. } if head.container_id == container_id => {
                head.canonical_path = public_canonical_path.child(&head.name);
            }
            RegistrationRequest::ContainerMember { .. }
            | RegistrationRequest::Struct { .. }
            | RegistrationRequest::Proc { .. }
            | RegistrationRequest::Const { .. }
            | RegistrationRequest::Specialization { .. } => {}
        }
    }
    vm.seen_instantiations.insert(
        public_canonical_path.module.clone(),
        InstantiationKey::new(public_name.to_string()),
        ComptimeInstantiation {
            decl_id,
            container_id,
        },
    );
}

fn rewrite_type_aggregate_name(ty: &mut Type, from: &Type, to: &Type) {
    match ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => {
            rewrite_type_aggregate_name(Arc::make_mut(element), from, to);
        }
        Type::Option(inner) => {
            rewrite_type_aggregate_name(Arc::make_mut(inner), from, to);
        }
        Type::ErrorUnion { error, payload } => {
            rewrite_type_aggregate_name(Arc::make_mut(error), from, to);
            rewrite_type_aggregate_name(Arc::make_mut(payload), from, to);
        }
        Type::Pointer { pointee, .. } => {
            rewrite_type_aggregate_name(Arc::make_mut(pointee), from, to);
        }
        _ if ty == from => {
            *ty = to.clone();
        }
        _ => {}
    }
}
