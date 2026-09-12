//! Semantic model, compile-time evaluation, type checking, and validation for YSA.

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

mod builtins;
mod comptime;
mod decls;
mod elaboration;
mod exports;
mod layout;
mod model;
mod native_c_abi;
mod reference_borrows;
mod reference_safety;
/// Reusable visitors and folders for the typed semantic tree.
pub mod sema_visit;
mod specialization;
/// Reusable visitors for source syntax trees.
pub mod syntax_visit;
mod typecheck;

pub use builtins::{
    BuiltinRuntime, builtin_module_path, builtin_module_registry, builtin_module_source,
    builtin_module_source_for_runtime, decl_table_from_decls, extend_decl_table_from_decls,
    package_source_path, source_module_decl_table, source_module_info,
    source_module_info_with_imports, standard_library_source_path,
};
pub use comptime::{
    ComptimeModuleInput, ComptimeValue, collect_link_directives_with_modules,
    collect_registration_requests, collect_registration_requests_for_proc_with_modules,
    collect_registration_requests_with_modules, evaluate_comptime_proc_with_modules,
    instantiate_proc_syntax_with_type_args,
};
pub use decls::{collect_containers, collect_decl_heads, collect_decl_table, normalize_decl_heads};
pub use elaboration::{
    elaborate_declared_module_with_requests, elaborated_containers, register_generated_container,
    register_generated_decl,
};
pub use exports::{collect_export_decls, collect_global_asm};
pub use layout::{
    collect_struct_table_from_heads, collect_struct_table_from_heads_with_imports,
    default_target_layout, elaborated_heads, extend_struct_table_from_decls, layout_of_type,
    source_module_struct_table, struct_table_from_decls, struct_table_from_decls_with_imports,
    validate_struct_layouts_from_heads, validate_struct_layouts_from_heads_with_imports,
};
pub use model::*;
pub use native_c_abi::{
    NativeCAbiRegisterKind, NativeCAggregatePassMode, NativeCAggregateReturnMode,
    classify_native_c_aggregate_fields_pass_mode, classify_native_c_aggregate_fields_return_mode,
    classify_native_c_aggregate_pass_mode, classify_native_c_aggregate_return_mode,
    native_c_extern_proc_uses_gc, validate_native_c_extern_proc_signature,
    validate_native_c_extern_type_support,
};
pub use reference_safety::validate_reference_safety;
pub use specialization::{
    instantiate_proc_head_with_type_args, specialization_key_from_type_args,
    specialization_registration_request,
};
pub use typecheck::{
    ProcBodyAnalysisContext, analyze_proc_body, analyze_proc_body_with_context,
    collect_type_references_with_heads, format_type_syntax, resolve_proc_head_syntax_types,
    typecheck_elaborated_module, typecheck_elaborated_module_headers,
};

/// Analyzes an in-memory module using builtin modules and an anonymous source identity.
#[must_use]
pub fn analyze(module: &syntax::ModuleSyntax) -> AnalysisResult {
    analyze_with_module_key(module, ModuleKey::SourcePath("<memory>".to_string().into()))
}

/// Analyzes a module with an explicit stable module identity.
#[must_use]
pub fn analyze_with_module_key(
    module: &syntax::ModuleSyntax,
    module_key: ModuleKey,
) -> AnalysisResult {
    analyze_with_registry(module, module_key, &builtin_module_registry())
}

/// Analyzes a module against an explicit imported-module registry.
#[must_use]
pub fn analyze_with_registry(
    module: &syntax::ModuleSyntax,
    module_key: ModuleKey,
    module_registry: &ModuleRegistry,
) -> AnalysisResult {
    let module_id = module_registry.next_module_id();
    let declared = build_declared_module(module, module_id, module_key);
    let RequestCollectionResult {
        requests,
        diagnostics: collected_diagnostics,
    } = collect_registration_requests(module, &declared);
    let elaborated = elaborate_declared_module_with_requests(&declared, requests);
    let typed = typecheck_elaborated_module(module, &elaborated.module, module_registry);
    let reserved_name_diagnostics = validate_semantic_module(&typed.module);
    let reference_diagnostics = validate_reference_safety([&typed.module]);

    AnalysisResult {
        module: typed.module,
        diagnostics: [
            collected_diagnostics,
            elaborated.diagnostics,
            typed.diagnostics,
            reserved_name_diagnostics,
            reference_diagnostics,
        ]
        .concat(),
    }
}

/// Builds declaration heads and containers without analyzing declaration bodies.
#[must_use]
pub fn build_declared_module(
    module: &syntax::ModuleSyntax,
    module_id: ModuleId,
    module_key: ModuleKey,
) -> DeclaredModule {
    let canonical_path = CanonicalPath::new(module_key.clone());
    let decl_heads = collect_decl_heads(module, &module_key);
    let containers = collect_containers(&decl_heads, canonical_path.clone());
    DeclaredModule {
        module_id,
        module_key,
        canonical_path,
        root_container: ContainerId(0),
        package: module.package.clone(),
        containers,
        source_heads: decl_heads,
    }
}

/// Elaborates a declared module without additional generated declarations.
#[must_use]
pub fn elaborate_declared_module(module: &DeclaredModule) -> ElaborationResult {
    elaborate_declared_module_with_requests(module, Vec::new())
}

/// Validates whole-module semantic invariants after type checking.
#[must_use]
pub fn validate_semantic_module(module: &SemanticModule) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut top_level_main_procs = Vec::new();

    for decl in &module.decls {
        match decl {
            Decl::Struct(item)
                if item.parent_container_id == module.root_container && item.name == "main" =>
            {
                diagnostics.push(Diagnostic::top_level_main_reserved(Some(
                    item.source_name.span,
                )));
            }
            Decl::Const(item)
                if item.container_id == module.root_container && item.name == "main" =>
            {
                diagnostics.push(Diagnostic::top_level_main_reserved(Some(
                    item.source_name.span,
                )));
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
            diagnostics.push(Diagnostic::top_level_main_not_unique(Some(
                proc.source_name.span,
            )));
        }
    }

    for proc in top_level_main_procs {
        if proc.comptime {
            diagnostics.push(Diagnostic::top_level_main_cannot_be_comptime(Some(
                proc.source_name.span,
            )));
        }
        if proc
            .params
            .iter()
            .any(|param| matches!(param.mode, ParamMode::Comptime))
        {
            diagnostics.push(Diagnostic::top_level_main_cannot_have_comptime_parameters(
                Some(proc.source_name.span),
            ));
        }
        if matches!(proc.return_type, Type::Type | Type::Module(_)) {
            diagnostics.push(Diagnostic::top_level_main_return_not_runtime(
                proc.return_type.display(),
                Some(proc.source_name.span),
            ));
        }
    }

    for decl in &module.decls {
        validate_decl_storage(decl, &mut diagnostics);
    }

    diagnostics
}

fn validate_decl_storage(decl: &Decl, diagnostics: &mut Vec<Diagnostic>) {
    match decl {
        Decl::Struct(item) => {
            for field in &item.fields {
                diagnose_invalid_atomic_storage(&field.ty, field.definition_span, diagnostics);
                if type_contains_allocator(&field.ty, AllocatorKind::Stack) {
                    diagnostics.push(Diagnostic::struct_field_stack_allocated_reference(
                        AllocatorKind::Stack.display(),
                        Some(field.definition_span),
                    ));
                }
            }
        }
        Decl::Proc(proc) => {
            diagnose_invalid_atomic_storage(&proc.return_type, proc.source_name.span, diagnostics);
            if type_contains_allocator(&proc.return_type, AllocatorKind::Stack) {
                diagnostics.push(Diagnostic::proc_return_stack_allocated_reference(
                    AllocatorKind::Stack.display(),
                    Some(proc.source_name.span),
                ));
            }
            for param in &proc.params {
                diagnose_invalid_atomic_storage(&param.binding.ty, param.name.span, diagnostics);
                if type_contains_allocator(&param.binding.ty, AllocatorKind::Stack) {
                    diagnostics.push(Diagnostic::proc_param_stack_allocated_reference(
                        AllocatorKind::Stack.display(),
                        Some(param.name.span),
                    ));
                }
            }
        }
        Decl::Const(item) => {
            diagnose_invalid_atomic_storage(&item.ty, item.source_name.span, diagnostics);
        }
        Decl::Protocol(_) => {}
    }
}

fn diagnose_invalid_atomic_storage(ty: &Type, span: Span, diagnostics: &mut Vec<Diagnostic>) {
    if ty.contains_invalid_atomic_storage() {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@atomic",
            "an integer, boolean, or non-GC pointer type",
            Some(span),
        ));
    }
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
