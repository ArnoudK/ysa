use ysa_diagnostics::Diagnostic;
use ysa_syntax as syntax;

mod builtins;
mod comptime;
mod decls;
mod elaboration;
mod layout;
mod model;
mod native_c_abi;
mod specialization;
mod syntax_visit;
mod typecheck;

pub use builtins::{
    builtin_module_registry, source_module_decl_table, source_module_info, source_module_members,
    source_module_members_from_heads, standard_library_source_path,
};
pub use comptime::{
    ComptimeModuleInput, collect_link_directives_with_modules, collect_registration_requests,
    collect_registration_requests_for_proc_with_modules,
    collect_registration_requests_with_modules, instantiate_proc_syntax_with_type_args,
};
pub use decls::{collect_containers, collect_decl_heads, collect_decl_table, normalize_decl_heads};
pub use elaboration::{
    elaborate_declared_module_with_requests, elaborated_containers, register_generated_container,
    register_generated_decl,
};
pub use layout::{
    collect_struct_table, collect_struct_table_from_heads, default_target_layout, elaborated_heads,
    layout_of_type, validate_struct_layouts_from_heads,
};
pub use model::*;
pub use native_c_abi::{
    NativeCAbiRegisterKind, NativeCAggregatePassMode, classify_native_c_aggregate_fields_pass_mode,
    classify_native_c_aggregate_pass_mode, validate_native_c_extern_proc_signature,
    validate_native_c_extern_type_support,
};
pub use specialization::{
    instantiate_proc_head_with_type_args, specialization_key_from_type_args,
    specialization_registration_request,
};
pub use typecheck::{
    analyze_proc_body, collect_type_references, collect_type_references_with_heads,
    format_type_syntax, resolve_proc_head_syntax_types, typecheck_elaborated_module,
    typecheck_elaborated_module_headers,
};

pub fn analyze(module: &syntax::ModuleSyntax) -> AnalysisResult {
    analyze_with_module_key(module, ModuleKey::SourcePath("<memory>".to_string().into()))
}

pub fn analyze_with_module_key(
    module: &syntax::ModuleSyntax,
    module_key: ModuleKey,
) -> AnalysisResult {
    analyze_with_registry(module, module_key, &builtin_module_registry())
}

pub fn analyze_with_registry(
    module: &syntax::ModuleSyntax,
    module_key: ModuleKey,
    module_registry: &ModuleRegistry,
) -> AnalysisResult {
    let declared = build_declared_module(module, module_key.clone());
    let RequestCollectionResult {
        requests,
        diagnostics: collected_diagnostics,
    } = collect_registration_requests(module, &declared);
    let elaborated = elaborate_declared_module_with_requests(&declared, requests);
    let typed = typecheck_elaborated_module(module, &elaborated.module, module_registry);
    let reserved_name_diagnostics = validate_semantic_module(&typed.module);

    AnalysisResult {
        module: typed.module,
        diagnostics: [
            collected_diagnostics,
            elaborated.diagnostics,
            typed.diagnostics,
            reserved_name_diagnostics,
        ]
        .concat(),
    }
}

pub fn build_declared_module(
    module: &syntax::ModuleSyntax,
    module_key: ModuleKey,
) -> DeclaredModule {
    let canonical_path = CanonicalPath::new(module_key.clone());
    let decl_heads = collect_decl_heads(module, &module_key);
    let containers = collect_containers(&decl_heads, canonical_path.clone());
    DeclaredModule {
        module_id: ModuleId(0),
        module_key,
        canonical_path,
        root_container: ContainerId(0),
        package: module.package.clone(),
        containers,
        source_heads: decl_heads,
    }
}

pub fn elaborate_declared_module(module: &DeclaredModule) -> ElaborationResult {
    elaborate_declared_module_with_requests(module, Vec::new())
}

pub fn validate_semantic_module(module: &SemanticModule) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut top_level_main_procs = Vec::new();

    for decl in &module.decls {
        match decl {
            Decl::Struct(item)
                if item.parent_container_id == module.root_container && item.name == "main" =>
            {
                diagnostics.push(Diagnostic::error(
                    "top-level `main` is reserved for the program entry proc",
                    Some(item.definition_span),
                ));
            }
            Decl::Const(item)
                if item.container_id == module.root_container && item.name == "main" =>
            {
                diagnostics.push(Diagnostic::error(
                    "top-level `main` is reserved for the program entry proc",
                    Some(item.definition_span),
                ));
            }
            Decl::Proc(proc)
                if proc.container_id == module.root_container && proc.name == "main" =>
            {
                top_level_main_procs.push(proc);
            }
            _ => {}
        }
    }

    if top_level_main_procs.len() > 1 {
        for proc in &top_level_main_procs {
            diagnostics.push(Diagnostic::error(
                "top-level `main` must be the unique program entry proc",
                Some(proc.definition_span),
            ));
        }
    }

    for proc in top_level_main_procs {
        if proc.comptime {
            diagnostics.push(Diagnostic::error(
                "top-level `main` cannot be a comptime proc",
                Some(proc.definition_span),
            ));
        }
        if proc
            .params
            .iter()
            .any(|param| matches!(param.mode, ParamMode::Comptime))
        {
            diagnostics.push(Diagnostic::error(
                "top-level `main` cannot have comptime-only parameters",
                Some(proc.definition_span),
            ));
        }
        if matches!(proc.return_type, Type::Type | Type::Module(_)) {
            diagnostics.push(Diagnostic::error(
                format!(
                    "top-level `main` must return a runtime value, got `{}`",
                    proc.return_type.display()
                ),
                Some(proc.definition_span),
            ));
        }
    }

    for decl in &module.decls {
        match decl {
            Decl::Struct(item) => {
                for field in &item.fields {
                    if type_contains_allocator(&field.ty, AllocatorKind::Stack) {
                        diagnostics.push(Diagnostic::error(
                            format!(
                                "struct fields cannot use `{}`-allocated reference types because they may escape the current frame",
                                AllocatorKind::Stack.display()
                            ),
                            Some(field.definition_span),
                        ));
                    }
                }
            }
            Decl::Proc(proc) => {
                if type_contains_allocator(&proc.return_type, AllocatorKind::Stack) {
                    diagnostics.push(Diagnostic::error(
                        format!(
                            "procedures cannot return `{}`-allocated reference types",
                            AllocatorKind::Stack.display()
                        ),
                        Some(proc.definition_span),
                    ));
                }
                for param in &proc.params {
                    if type_contains_allocator(&param.binding.ty, AllocatorKind::Stack) {
                        diagnostics.push(Diagnostic::error(
                            format!(
                                "procedure parameters cannot use `{}`-allocated reference types",
                                AllocatorKind::Stack.display()
                            ),
                            Some(param.binding.definition_span),
                        ));
                    }
                }
            }
            Decl::Protocol(_) | Decl::Const(_) => {}
        }
    }

    diagnostics
}

pub(crate) fn type_contains_allocator(ty: &Type, allocator: AllocatorKind) -> bool {
    match ty {
        Type::Slice {
            element,
            allocator: Some(found),
            ..
        } => *found == allocator || type_contains_allocator(element, allocator),
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element) => type_contains_allocator(element, allocator),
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
            params
                .iter()
                .any(|param| type_contains_allocator(&param.ty, allocator))
                || type_contains_allocator(return_type, allocator)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
