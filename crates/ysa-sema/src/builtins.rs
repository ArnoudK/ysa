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
        ModuleInfo {
            decls: builtin_module_members(&[
                ("debug", Type::Module(std_debug.clone()), std_debug.clone()),
                ("mem", Type::Module(std_mem.clone()), std_mem),
                ("builtin", Type::Module(std_builtin.clone()), std_builtin),
            ]),
            structs: StructTable::default(),
            proc_heads: HashMap::new(),
        },
    );

    registry.insert(
        std_debug.clone(),
        ModuleInfo {
            decls: builtin_module_members(&[("print", Type::Unknown, std_debug.child("print"))]),
            structs: StructTable::default(),
            proc_heads: HashMap::new(),
        },
    );

    registry
}

pub fn source_module_members(module: &SemanticModule) -> DeclTable {
    let mut members = DeclTable::default();
    members.register_container_parent(module.root_container, None);
    for decl in &module.decls {
        match decl {
            Decl::Struct(item) if item.parent_container_id == module.root_container => {
                let aggregate = Type::Aggregate(AggregateType {
                    decl_id: item.decl_id,
                    module_key: Some(item.canonical_path.module.clone()),
                    name: item.name.clone(),
                });
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: module.root_container,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: aggregate.clone(),
                    const_value: Some(Value::Type(aggregate)),
                });
            }
            Decl::Const(item) if item.container_id == module.root_container => {
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: module.root_container,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: item.ty.clone(),
                    const_value: item.value.const_value.clone(),
                });
            }
            Decl::Proc(item) if item.container_id == module.root_container => {
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: module.root_container,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Unknown,
                    const_value: None,
                });
            }
            _ => {}
        }
    }
    members
}

pub fn source_module_decl_table(module: &SemanticModule) -> DeclTable {
    let mut table = DeclTable::default();
    for container in &module.containers {
        table.register_container_parent(container.container_id, container.parent_container_id);
    }

    for decl in &module.decls {
        match decl {
            Decl::Struct(item) => {
                let aggregate = Type::Aggregate(AggregateType {
                    decl_id: item.decl_id,
                    module_key: Some(item.canonical_path.module.clone()),
                    name: item.name.clone(),
                });
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.parent_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: aggregate.clone(),
                    const_value: Some(Value::Type(aggregate)),
                });
            }
            Decl::Const(item) => {
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: item.ty.clone(),
                    const_value: item.value.const_value.clone(),
                });
            }
            Decl::Proc(item) => {
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Unknown,
                    const_value: None,
                });
            }
        }
    }

    table
}

pub fn source_module_info(module: &SemanticModule) -> ModuleInfo {
    let heads = module
        .decls
        .iter()
        .map(|decl| match decl {
            Decl::Struct(item) => DeclHead::Struct(item.clone()),
            Decl::Const(item) => DeclHead::Const(ConstHead {
                decl_id: item.decl_id,
                container_id: item.container_id,
                canonical_path: item.canonical_path.clone(),
                name: item.name.clone(),
                definition_span: item.definition_span,
                note: item.note.clone(),
            }),
            Decl::Proc(item) => DeclHead::Proc(ProcHead {
                decl_id: item.decl_id,
                container_id: item.container_id,
                canonical_path: item.canonical_path.clone(),
                name: item.name.clone(),
                definition_span: item.definition_span,
                note: item.note.clone(),
                comptime: item.comptime,
                params: item.params.clone(),
                return_type: item.return_type.clone(),
            }),
        })
        .collect::<Vec<_>>();
    let mut proc_heads = HashMap::new();
    for decl in &module.decls {
        if let Decl::Proc(item) = decl {
            proc_heads.insert(
                item.canonical_path.clone(),
                ProcHead {
                    decl_id: item.decl_id,
                    container_id: item.container_id,
                    canonical_path: item.canonical_path.clone(),
                    name: item.name.clone(),
                    definition_span: item.definition_span,
                    note: item.note.clone(),
                    comptime: item.comptime,
                    params: item.params.clone(),
                    return_type: item.return_type.clone(),
                },
            );
        }
    }
    ModuleInfo {
        decls: source_module_decl_table(module),
        structs: collect_struct_table_from_heads(heads.iter()),
        proc_heads,
    }
}

pub fn source_module_members_from_heads<'a>(
    root_container_id: ContainerId,
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> DeclTable {
    source_module_members_from_decls(root_container_id, heads.into_iter().cloned())
}

fn source_module_members_from_decls(
    root_container_id: ContainerId,
    decls: impl IntoIterator<Item = DeclHead>,
) -> DeclTable {
    let mut members = DeclTable::default();
    members.register_container_parent(root_container_id, None);
    for decl in decls {
        match decl {
            DeclHead::Struct(item) if item.parent_container_id == root_container_id => {
                let aggregate = Type::Aggregate(AggregateType {
                    decl_id: item.decl_id,
                    module_key: Some(item.canonical_path.module.clone()),
                    name: item.name.clone(),
                });
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: root_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: aggregate.clone(),
                    const_value: Some(Value::Type(aggregate)),
                });
            }
            DeclHead::Const(item) if item.container_id == root_container_id => {
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: root_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Unknown,
                    const_value: None,
                });
            }
            DeclHead::Proc(item) if item.container_id == root_container_id => {
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: root_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Unknown,
                    const_value: None,
                });
            }
            _ => {}
        }
    }
    members
}

fn builtin_module_members(entries: &[(&str, Type, CanonicalPath)]) -> DeclTable {
    let mut table = DeclTable::default();
    table.register_container_parent(ContainerId(0), None);
    for (index, (name, ty, canonical_path)) in entries.iter().enumerate() {
        table.insert(DeclInfo {
            decl_id: DeclId(index as u32),
            name: (*name).to_string(),
            owner_container_id: ContainerId(0),
            container_id: ContainerId(0),
            definition_span: Span::new(0, 0),
            canonical_path: canonical_path.clone(),
            ty: ty.clone(),
            const_value: None,
        });
    }
    table
}
