use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;
use ysa_syntax::syntax_visit::SyntaxVisitor;
use ysa_target::Target;

use crate::{
    AggregateKind, AggregateType, Decl, DeclInfo, DeclTable, ModuleId, ModuleInfo, ModuleKey,
    ModuleRegistry, ProcTypeParam, SemanticModule, StructTable, Type, Value, build_declared_module,
    collect_registration_requests, elaborate_declared_module_with_requests,
    typecheck_elaborated_module,
};

pub(crate) fn resolve_import_target(
    current_module: &ModuleKey,
    target: &str,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ModuleKey> {
    match target {
        "std" => Some(ModuleKey::SourcePath(standard_library_source_path().into())),
        "builtin" => Some(ModuleKey::SourcePath(builtin_module_path().into())),
        other if is_package_import_name(other) => {
            Some(ModuleKey::SourcePath(package_source_path(other).into()))
        }
        other
            if other.starts_with('.')
                && Path::new(other)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("ysa")) =>
        {
            Some(ModuleKey::SourcePath(
                normalize_import_path(current_module, other).into(),
            ))
        }
        _ => {
            diagnostics.push(Diagnostic::invalid_import_path(Some(span)));
            None
        }
    }
}

/// Returns the stable source identity of the compiler-generated builtin module.
#[must_use]
pub const fn builtin_module_path() -> &'static str {
    "builtin:builtin"
}

/// Generates the builtin module for one compilation target.
#[must_use]
pub fn builtin_module_source(target: Target) -> String {
    builtin_module_source_for_runtime(target, BuiltinRuntime::Hosted)
}

/// Runtime selected for compiler-generated standard-library configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BuiltinRuntime {
    /// The executable uses the host C runtime.
    #[default]
    Hosted,
    /// The executable calls the operating-system kernel directly.
    Kernel,
}

impl BuiltinRuntime {
    const fn name(self) -> &'static str {
        match self {
            Self::Hosted => "hosted",
            Self::Kernel => "kernel",
        }
    }
}

/// Generates the builtin module for one target and runtime.
#[must_use]
pub fn builtin_module_source_for_runtime(target: Target, runtime: BuiltinRuntime) -> String {
    let mut source = format!(
        "pub Kind :: tag {{\n    native : void,\n    javascript : void,\n}}\n\npub Arch :: tag {{\n    none : void,\n    x86_64 : void,\n    aarch64 : void,\n}}\n\npub Os :: tag {{\n    none : void,\n    linux : void,\n    windows : void,\n}}\n\npub Runtime :: tag {{\n    hosted : void,\n    kernel : void,\n}}\n\npub TargetInfo :: struct {{\n    kind : Kind,\n    arch : Arch,\n    os : Os,\n    triple : string,\n}}\n\npub target :: TargetInfo.{{\n    kind: Kind.{kind}{{}},\n    arch: Arch.{arch}{{}},\n    os: Os.{os}{{}},\n    triple: \"{triple}\",\n}}\n\npub runtime :: Runtime.{runtime}{{}}\n",
        kind = target.kind_name(),
        arch = target.arch_name(),
        os = target.os_name(),
        triple = target.name(),
        runtime = runtime.name(),
    );
    source.push('\n');
    source.push_str(include_str!("builtin_memory.ysa"));
    source
}

fn is_package_import_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Returns the canonical module identity for a named package import.
#[must_use]
pub fn package_source_path(name: &str) -> String {
    format!("package:{name}/lib.ysa")
}

/// Public standard library source path semantic operation.
#[must_use]
pub fn standard_library_source_path() -> String {
    if let Some(root) = std::env::var_os("YSA_STD_ROOT") {
        return normalize_path(&PathBuf::from(root).join("std.ysa"));
    }
    if let Ok(executable) = std::env::current_exe()
        && let Some(directory) = executable.parent()
    {
        let path = directory.join("std/std.ysa");
        if path.is_file() {
            return normalize_path(&path);
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|path| path.parent())
        .unwrap_or(manifest_dir);
    normalize_path(&repo_root.join("std").join("std.ysa"))
}

fn normalize_import_path(current_module: &ModuleKey, target: &str) -> String {
    let ModuleKey::SourcePath(current_path) = current_module else {
        return target.to_string();
    };
    let base_dir = Path::new(current_path.as_ref())
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = base_dir.join(target);
    normalize_path(&joined)
}

fn normalize_path(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir => normalized.push("/"),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

/// Public builtin module registry semantic operation.
#[must_use]
pub fn builtin_module_registry() -> ModuleRegistry {
    load_standard_library_registry()
}

fn load_standard_library_registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::new();
    let mut visited = HashSet::<String>::new();
    let mut next_module_id = 0;
    let Some(target) = Target::host() else {
        panic!(
            "YSA does not support host `{}-{}`",
            std::env::consts::ARCH,
            std::env::consts::OS
        );
    };
    load_generated_module(
        builtin_module_path(),
        &builtin_module_source(target),
        &mut visited,
        &mut registry,
        &mut next_module_id,
    );
    load_standard_library_module(
        &standard_library_source_path(),
        &mut visited,
        &mut registry,
        &mut next_module_id,
    );
    registry
}

fn load_generated_module(
    path: &str,
    source: &str,
    visited: &mut HashSet<String>,
    registry: &mut ModuleRegistry,
    next_module_id: &mut u32,
) {
    if !visited.insert(path.to_string()) {
        return;
    }
    let module_id = ModuleId(*next_module_id);
    *next_module_id = next_module_id
        .checked_add(1)
        .unwrap_or_else(|| panic!("builtin module id arena exhausted"));
    let parsed = ysa_syntax::parse(source);
    assert!(
        parsed.diagnostics.is_empty(),
        "failed to parse builtin module"
    );
    let module_key = ModuleKey::SourcePath(path.to_string().into());
    let declared = build_declared_module(&parsed.module, module_id, module_key);
    let requests = collect_registration_requests(&parsed.module, &declared);
    let elaborated = elaborate_declared_module_with_requests(&declared, requests.requests);
    let typed = typecheck_elaborated_module(&parsed.module, &elaborated.module, registry);
    assert!(
        typed.diagnostics.is_empty(),
        "failed to typecheck builtin module: {:?}",
        typed.diagnostics
    );
    registry.insert(source_module_info(&typed.module));
}

fn load_standard_library_module(
    path: &str,
    visited: &mut HashSet<String>,
    registry: &mut ModuleRegistry,
    next_module_id: &mut u32,
) {
    if !visited.insert(path.to_string()) {
        return;
    }
    let module_id = ModuleId(*next_module_id);
    *next_module_id = next_module_id
        .checked_add(1)
        .unwrap_or_else(|| panic!("standard library module id arena exhausted"));

    let source = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("failed to read standard library module `{path}`: {error}"));
    let parsed = ysa_syntax::parse(&source);
    assert!(
        parsed.diagnostics.is_empty(),
        "failed to parse standard library module `{path}`: {:?}",
        parsed.diagnostics
    );
    let module_key = ModuleKey::SourcePath(path.to_string().into());

    let imports = collect_std_import_module_keys(&parsed.module, &module_key);
    for import in &imports {
        let ModuleKey::SourcePath(import_path) = import else {
            continue;
        };
        load_standard_library_module(import_path, visited, registry, next_module_id);
    }

    let declared = build_declared_module(&parsed.module, module_id, module_key.clone());
    let requests = collect_registration_requests(&parsed.module, &declared);
    let elaborated = elaborate_declared_module_with_requests(&declared, requests.requests);
    let typed = typecheck_elaborated_module(&parsed.module, &elaborated.module, registry);
    let info = source_module_info(&typed.module);
    registry.insert(info);
}

fn collect_std_import_module_keys(
    module: &ysa_syntax::ModuleSyntax,
    current_module: &ModuleKey,
) -> Vec<ModuleKey> {
    let mut collector = StdImportCollector {
        current_module,
        imports: Vec::new(),
    };
    collector.visit_module(module);
    collector.imports
}

struct StdImportCollector<'a> {
    current_module: &'a ModuleKey,
    imports: Vec<ModuleKey>,
}

impl<'a> SyntaxVisitor<'a> for StdImportCollector<'_> {
    fn visit_expr(&mut self, expr: &'a syntax::ExprSyntax) {
        if let syntax::ExprSyntax::Call(callee, args, _) = expr
            && let syntax::ExprSyntax::Builtin(name) = callee.as_ref()
            && name.kind == syntax::BuiltinKind::Import
            && let Some(syntax::ExprSyntax::String(target, span)) = args.first()
            && let Some(module_key) =
                resolve_import_target(self.current_module, target, *span, &mut Vec::new())
        {
            self.imports.push(module_key);
        }
        syntax::syntax_visit::walk_expr(self, expr);
    }
}

/// Public source module decl table semantic operation.
#[must_use]
pub fn source_module_decl_table(module: &SemanticModule) -> DeclTable {
    let mut table = DeclTable::default();
    for container in &module.containers {
        table.register_container_parent(container.container_id, container.parent_container_id);
    }

    extend_decl_table_from_decls(&mut table, module.decls.iter(), module.module_id);

    table
}

/// Public decl table from decls semantic operation.
pub fn decl_table_from_decls<'a>(
    decls: impl IntoIterator<Item = &'a Decl>,
    module_id: ModuleId,
) -> DeclTable {
    let mut table = DeclTable::default();
    extend_decl_table_from_decls(&mut table, decls, module_id);
    table
}

/// Public extend decl table from decls semantic operation.
pub fn extend_decl_table_from_decls<'a>(
    table: &mut DeclTable,
    decls: impl IntoIterator<Item = &'a Decl>,
    module_id: ModuleId,
) {
    for decl in decls {
        insert_decl_info(table, decl, module_id);
    }
}

fn insert_decl_info(table: &mut DeclTable, decl: &Decl, module_id: ModuleId) {
    match decl {
        Decl::Struct(item) => {
            table.register_container_parent(item.container_id, Some(item.parent_container_id));
            let identity = AggregateType {
                decl_id: item.decl_id,
                module_key: Some(item.canonical_path.module.clone()),
                generated_identity: item.generated_identity.clone(),
                name: item.name.clone().into(),
            };
            let aggregate = match item.kind {
                AggregateKind::Flags(repr) => Type::Flags {
                    aggregate: identity,
                    repr,
                },
                _ => Type::Aggregate(identity),
            };
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.parent_container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: aggregate.clone(),
                const_value: Some(Value::Type(aggregate)),
            });
        }
        Decl::Protocol(item) => {
            table.register_container_parent(item.container_id, Some(item.parent_container_id));
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.parent_container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: Type::Type,
                const_value: None,
            });
        }
        Decl::Const(item) => {
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: item.ty.clone(),
                const_value: item.value.const_value.clone(),
            });
        }
        Decl::Proc(item) => {
            let ty = Type::Proc {
                params: item
                    .params
                    .iter()
                    .map(|param| ProcTypeParam {
                        name: param.binding.name.clone(),
                        ty: param.binding.ty.clone(),
                    })
                    .collect(),
                return_type: Arc::new(item.return_type.clone()),
            };
            table.insert(DeclInfo {
                decl_id: item.decl_id,
                module_id,
                name: item.name.clone(),
                visibility: item.visibility,
                owner_container_id: item.container_id,
                container_id: item.container_id,
                definition_span: item.source_name.span,
                canonical_path: item.canonical_path.clone(),
                ty: ty.clone(),
                const_value: Some(Value::ProcRef {
                    canonical_path: item.canonical_path.clone(),
                    module_id,
                    decl_id: item.decl_id,
                    ty,
                }),
            });
        }
    }
}

/// Public source module info semantic operation.
#[must_use]
pub fn source_module_info(module: &SemanticModule) -> ModuleInfo {
    source_module_info_with_imports(module, &StructTable::default())
}

/// Builds source-module metadata while resolving layouts that contain imported aggregates.
#[must_use]
pub fn source_module_info_with_imports(
    module: &SemanticModule,
    imported_structs: &StructTable,
) -> ModuleInfo {
    ModuleInfo {
        module_id: module.module_id,
        module_key: module.module_key.clone(),
        decls: source_module_decl_table(module),
        structs: crate::struct_table_from_decls_with_imports(module.decls.iter(), imported_structs),
        proc_heads: module.proc_heads(),
        protocol_heads: module.protocol_heads(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_builtin_target_is_an_ordinary_typed_constant() {
        let registry = builtin_module_registry();
        let module = registry
            .get_by_module_key(&ModuleKey::SourcePath(builtin_module_path().into()))
            .unwrap_or_else(|| panic!("builtin module was not registered"));
        let target = module
            .decls
            .resolve_member(crate::ContainerId(0), "target")
            .unwrap_or_else(|| panic!("builtin target was not registered"));
        let Some(Value::Struct(fields)) = &target.const_value else {
            panic!("builtin target is not a compile-time struct value");
        };
        assert!(fields.iter().any(|(name, value)| {
            name == "os" && matches!(value, Value::Variant { name, .. } if name == Target::host().unwrap_or_else(|| panic!("unsupported test host")).os_name())
        }));
    }
}
