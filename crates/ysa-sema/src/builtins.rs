use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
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
        "std" => Some(ModuleKey::SourcePath(standard_library_source_path().into())),
        "builtin" => Some(ModuleKey::Builtin("builtin:builtin".to_string().into())),
        other if other.starts_with('.') && other.ends_with(".ysa") => {
            normalize_import_path(current_module, other)
                .map(|path| ModuleKey::SourcePath(path.into()))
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

pub fn standard_library_source_path() -> String {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|path| path.parent())
        .unwrap_or(manifest_dir);
    normalize_path(&repo_root.join("std").join("std.ysa"))
}

fn normalize_import_path(current_module: &ModuleKey, target: &str) -> Option<String> {
    let ModuleKey::SourcePath(current_path) = current_module else {
        return Some(target.to_string());
    };
    let base_dir = Path::new(current_path.as_ref())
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
    load_standard_library_registry()
}

fn load_standard_library_registry() -> ModuleRegistry {
    let mut registry = ModuleRegistry::new();
    let mut visited = HashSet::<String>::new();
    load_standard_library_module(&standard_library_source_path(), &mut visited, &mut registry);
    registry
}

fn load_standard_library_module(
    path: &str,
    visited: &mut HashSet<String>,
    registry: &mut ModuleRegistry,
) {
    if !visited.insert(path.to_string()) {
        return;
    }

    let source = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("failed to read standard library module `{path}`: {error}"));
    let parsed = ysa_syntax::parse(&source);
    if !parsed.diagnostics.is_empty() {
        panic!(
            "failed to parse standard library module `{path}`: {:?}",
            parsed.diagnostics
        );
    }
    let module_key = ModuleKey::SourcePath(path.to_string().into());

    let imports = collect_std_import_module_keys(&parsed.module, &module_key);
    for import in &imports {
        let ModuleKey::SourcePath(import_path) = import else {
            continue;
        };
        load_standard_library_module(import_path, visited, registry);
    }

    let declared = build_declared_module(&parsed.module, module_key.clone());
    let requests = collect_registration_requests(&parsed.module, &declared);
    let elaborated = elaborate_declared_module_with_requests(&declared, requests.requests);
    let typed = typecheck_elaborated_module(&parsed.module, &elaborated.module, registry);
    let info = source_module_info(&typed.module);
    registry.insert(CanonicalPath::new(module_key), info);
}

fn collect_std_import_module_keys(
    module: &ysa_syntax::ModuleSyntax,
    current_module: &ModuleKey,
) -> Vec<ModuleKey> {
    let mut imports = Vec::new();
    for item in &module.items {
        collect_std_imports_from_item(item, current_module, &mut imports);
    }
    imports
}

fn collect_std_imports_from_item(
    item: &ysa_syntax::ItemSyntax,
    current_module: &ModuleKey,
    imports: &mut Vec<ModuleKey>,
) {
    match item {
        ysa_syntax::ItemSyntax::Directive(item) => {
            collect_std_imports_from_expr(&item.expr, current_module, imports)
        }
        ysa_syntax::ItemSyntax::Struct(item) => {
            for member in &item.members {
                if let ysa_syntax::StructMemberSyntax::Item(item) = member {
                    collect_std_imports_from_item(item, current_module, imports);
                }
            }
        }
        ysa_syntax::ItemSyntax::Const(item) => {
            collect_std_imports_from_expr(&item.value, current_module, imports)
        }
        ysa_syntax::ItemSyntax::Proc(item) => {
            for statement in &item.body.statements {
                collect_std_imports_from_stmt(statement, current_module, imports);
            }
        }
        ysa_syntax::ItemSyntax::Tag(_)
        | ysa_syntax::ItemSyntax::Error(_)
        | ysa_syntax::ItemSyntax::Protocol(_) => {}
    }
}

fn collect_std_imports_from_stmt(
    statement: &ysa_syntax::StmtSyntax,
    current_module: &ModuleKey,
    imports: &mut Vec<ModuleKey>,
) {
    match statement {
        ysa_syntax::StmtSyntax::Binding(binding) => {
            collect_std_imports_from_expr(&binding.value, current_module, imports)
        }
        ysa_syntax::StmtSyntax::Assign(assign) => {
            collect_std_imports_from_expr(&assign.value, current_module, imports);
        }
        ysa_syntax::StmtSyntax::Match(statement) => {
            collect_std_imports_from_expr(&statement.value, current_module, imports);
            for arm in &statement.arms {
                for statement in &arm.block.statements {
                    collect_std_imports_from_stmt(statement, current_module, imports);
                }
            }
        }
        ysa_syntax::StmtSyntax::For(statement) => {
            match &statement.source {
                ysa_syntax::ForSourceSyntax::Expr(expr) => {
                    collect_std_imports_from_expr(expr, current_module, imports)
                }
                ysa_syntax::ForSourceSyntax::Range { start, end, .. } => {
                    collect_std_imports_from_expr(start, current_module, imports);
                    collect_std_imports_from_expr(end, current_module, imports);
                }
            }
            for statement in &statement.body.statements {
                collect_std_imports_from_stmt(statement, current_module, imports);
            }
        }
        ysa_syntax::StmtSyntax::While(statement) => {
            collect_std_imports_from_expr(&statement.condition, current_module, imports);
            for statement in &statement.body.statements {
                collect_std_imports_from_stmt(statement, current_module, imports);
            }
        }
        ysa_syntax::StmtSyntax::Defer(block) => {
            for statement in &block.statements {
                collect_std_imports_from_stmt(statement, current_module, imports);
            }
        }
        ysa_syntax::StmtSyntax::Give(expr)
        | ysa_syntax::StmtSyntax::Return(Some(expr))
        | ysa_syntax::StmtSyntax::Expr(expr) => {
            collect_std_imports_from_expr(expr, current_module, imports)
        }
        ysa_syntax::StmtSyntax::Return(None) => {}
        ysa_syntax::StmtSyntax::Break(_) | ysa_syntax::StmtSyntax::Continue(_) => {}
    }
}

fn collect_std_imports_from_expr(
    expr: &ysa_syntax::ExprSyntax,
    current_module: &ModuleKey,
    imports: &mut Vec<ModuleKey>,
) {
    match expr {
        ysa_syntax::ExprSyntax::Call(callee, args) => {
            if let ysa_syntax::ExprSyntax::Builtin(name) = callee.as_ref()
                && name.name == "import"
                && let Some(ysa_syntax::ExprSyntax::String(target, span)) = args.first()
            {
                if let Some(module_key) =
                    resolve_import_target(current_module, target, *span, &mut Vec::new())
                {
                    imports.push(module_key);
                }
            }
            collect_std_imports_from_expr(callee, current_module, imports);
            for arg in args {
                collect_std_imports_from_expr(arg, current_module, imports);
            }
        }
        ysa_syntax::ExprSyntax::Field(base, _) => {
            collect_std_imports_from_expr(base, current_module, imports)
        }
        ysa_syntax::ExprSyntax::Index(base, index, _) => {
            collect_std_imports_from_expr(base, current_module, imports);
            collect_std_imports_from_expr(index, current_module, imports);
        }
        ysa_syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => {
            collect_std_imports_from_expr(base, current_module, imports);
            collect_std_imports_from_expr(start, current_module, imports);
            if let Some(end) = end {
                collect_std_imports_from_expr(end, current_module, imports);
            }
        }
        ysa_syntax::ExprSyntax::TagValue(callee, value, _) => {
            collect_std_imports_from_expr(callee, current_module, imports);
            if let Some(value) = value {
                collect_std_imports_from_expr(value, current_module, imports);
            }
        }
        ysa_syntax::ExprSyntax::StructValue(_, fields, _) => {
            for field in fields {
                collect_std_imports_from_expr(&field.value, current_module, imports);
            }
        }
        ysa_syntax::ExprSyntax::ArrayValue(values, _) => {
            for value in values {
                collect_std_imports_from_expr(value, current_module, imports);
            }
        }
        ysa_syntax::ExprSyntax::AddressOf(inner, _)
        | ysa_syntax::ExprSyntax::Not(inner, _)
        | ysa_syntax::ExprSyntax::Deref(inner, _)
        | ysa_syntax::ExprSyntax::Try(inner, _)
        | ysa_syntax::ExprSyntax::Neg(inner, _) => {
            collect_std_imports_from_expr(inner, current_module, imports)
        }
        ysa_syntax::ExprSyntax::OrElse(lhs, rhs, _)
        | ysa_syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
            collect_std_imports_from_expr(lhs, current_module, imports);
            collect_std_imports_from_expr(rhs, current_module, imports);
        }
        ysa_syntax::ExprSyntax::Catch { expr, block, .. } => {
            collect_std_imports_from_expr(expr, current_module, imports);
            for statement in &block.statements {
                collect_std_imports_from_stmt(statement, current_module, imports);
            }
        }
        ysa_syntax::ExprSyntax::Builtin(_)
        | ysa_syntax::ExprSyntax::Name(_)
        | ysa_syntax::ExprSyntax::InferredMember(_)
        | ysa_syntax::ExprSyntax::Int(_, _)
        | ysa_syntax::ExprSyntax::Float(_, _)
        | ysa_syntax::ExprSyntax::Bool(_, _)
        | ysa_syntax::ExprSyntax::String(_, _)
        | ysa_syntax::ExprSyntax::StructType(_, _)
        | ysa_syntax::ExprSyntax::Type(_) => {}
    }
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
                    name: item.name.clone().into(),
                });
                members.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone().into(),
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
                    name: item.name.clone().into(),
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
                    name: item.name.clone().into(),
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
                    name: item.name.clone().into(),
                });
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone().into(),
                    owner_container_id: item.parent_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: aggregate.clone(),
                    const_value: Some(Value::Type(aggregate)),
                });
            }
            Decl::Protocol(item) => {
                table.insert(DeclInfo {
                    decl_id: item.decl_id,
                    name: item.name.clone(),
                    owner_container_id: item.parent_container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: Type::Type,
                    const_value: None,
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
                    name: item.name.clone(),
                    owner_container_id: item.container_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    canonical_path: item.canonical_path.clone(),
                    ty: ty.clone(),
                    const_value: Some(Value::ProcRef {
                        canonical_path: item.canonical_path.clone(),
                        ty,
                    }),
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
            Decl::Protocol(item) => DeclHead::Protocol(item.clone()),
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
    let mut protocol_heads = HashMap::new();
    for decl in &module.decls {
        match decl {
            Decl::Proc(item) => {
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
            Decl::Protocol(item) => {
                protocol_heads.insert(item.decl_id, item.clone());
            }
            Decl::Struct(_) | Decl::Const(_) => {}
        }
    }
    ModuleInfo {
        decls: source_module_decl_table(module),
        structs: collect_struct_table_from_heads(heads.iter()),
        proc_heads,
        protocol_heads,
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
                    name: item.name.clone().into(),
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
