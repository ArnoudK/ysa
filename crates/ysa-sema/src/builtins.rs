use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
};

use ysa_diagnostics::{Diagnostic, Span};

use crate::*;

pub(crate) fn resolve_import_target(
    current_module: &ModuleKey,
    target: &str,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ModuleKey> {
    match target {
        "std" => Some(ModuleKey::Builtin("builtin:std".to_string())),
        "builtin" => Some(ModuleKey::Builtin("builtin:builtin".to_string())),
        other if other.starts_with('.') && other.ends_with(".ysa") => {
            normalize_import_path(current_module, other).map(ModuleKey::SourcePath)
        }
        _ => {
            diagnostics.push(Diagnostic::error(
                "@import paths must start with `.` and end with `.ysa`; only builtin imports like `std` may omit that form",
                Some(span),
            ));
            None
        }
    }
}

fn normalize_import_path(current_module: &ModuleKey, target: &str) -> Option<String> {
    let ModuleKey::SourcePath(current_path) = current_module else {
        return Some(target.to_string());
    };
    let base_dir = Path::new(current_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = base_dir.join(target);
    Some(normalize_path(&joined))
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

pub fn builtin_module_registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::new();

    let std_root = CanonicalPath::new(ModuleKey::Builtin("builtin:std".to_string()));
    let std_debug = std_root.child("debug");
    let std_mem = std_root.child("mem");
    let std_builtin = std_root.child("builtin");

    registry.insert(
        std_root.clone(),
        ModuleMembers {
            members: HashMap::from([
                (
                    "debug".to_string(),
                    ModuleMemberInfo {
                        canonical_path: std_debug.clone(),
                        definition_span: Span::new(0, 0),
                        ty: Type::Module(std_debug.clone()),
                    },
                ),
                (
                    "mem".to_string(),
                    ModuleMemberInfo {
                        canonical_path: std_mem.clone(),
                        definition_span: Span::new(0, 0),
                        ty: Type::Module(std_mem),
                    },
                ),
                (
                    "builtin".to_string(),
                    ModuleMemberInfo {
                        canonical_path: std_builtin.clone(),
                        definition_span: Span::new(0, 0),
                        ty: Type::Module(std_builtin),
                    },
                ),
            ]),
        },
    );

    registry.insert(
        std_debug.clone(),
        ModuleMembers {
            members: HashMap::from([(
                "print".to_string(),
                ModuleMemberInfo {
                    canonical_path: std_debug.child("print"),
                    definition_span: Span::new(0, 0),
                    ty: Type::Unknown,
                },
            )]),
        },
    );

    registry
}

pub fn source_module_members(module: &SemanticModule) -> ModuleMembers {
    let mut members = HashMap::new();
    for decl in &module.decls {
        match decl {
            Decl::Struct(item) if item.parent_container_id == module.root_container => {
                members.insert(
                    item.name.clone(),
                    ModuleMemberInfo {
                        canonical_path: item.canonical_path.clone(),
                        definition_span: item.definition_span,
                        ty: Type::Struct(item.name.clone()),
                    },
                );
            }
            Decl::Proc(item) if item.container_id == module.root_container => {
                members.insert(
                    item.name.clone(),
                    ModuleMemberInfo {
                        canonical_path: item.canonical_path.clone(),
                        definition_span: item.definition_span,
                        ty: Type::Unknown,
                    },
                );
            }
            _ => {}
        }
    }
    ModuleMembers { members }
}
