use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

use ysa_db::{Database, SourceId};
use ysa_sema::standard_library_source_path;
use ysa_syntax::{
    ExprSyntax, ItemSyntax, ModuleSyntax, PlaceProjectionSyntax, PlaceSyntax, StmtSyntax,
    StructMemberSyntax, parse,
};

pub(crate) fn load_source_graph(
    db: &mut Database,
    path: &str,
    visited: &mut HashSet<String>,
) -> Result<SourceId, std::io::Error> {
    if visited.contains(path) {
        return Ok(source_id_by_path(db, path).expect("visited source must exist in db"));
    }

    let source = fs::read_to_string(path)?;
    let source_id = db.insert_source(path.to_string(), source.clone());
    visited.insert(path.to_string());

    let parsed = parse(&source);
    for import in collect_source_imports(&parsed.module) {
        let import_path = normalize_relative_import(path, &import);
        load_source_graph(db, &import_path, visited)?;
    }

    Ok(source_id)
}

fn collect_source_imports(module: &ModuleSyntax) -> Vec<String> {
    let mut imports = Vec::new();
    for item in &module.items {
        collect_item_imports(item, &mut imports);
    }
    imports
}

fn collect_item_imports(item: &ItemSyntax, imports: &mut Vec<String>) {
    match item {
        ItemSyntax::Directive(item) => collect_expr_imports(&item.expr, imports),
        ItemSyntax::Struct(item) => {
            for member in &item.members {
                if let StructMemberSyntax::Item(item) = member {
                    collect_item_imports(item, imports);
                }
            }
        }
        ItemSyntax::Const(item) => collect_expr_imports(&item.value, imports),
        ItemSyntax::Tag(_) | ItemSyntax::Error(_) | ItemSyntax::Protocol(_) => {}
        ItemSyntax::Proc(item) => {
            for statement in &item.body.statements {
                collect_stmt_imports(statement, imports);
            }
        }
    }
}

fn collect_stmt_imports(statement: &StmtSyntax, imports: &mut Vec<String>) {
    match statement {
        StmtSyntax::Binding(binding) => collect_expr_imports(&binding.value, imports),
        StmtSyntax::Assign(assign) => {
            collect_place_imports(&assign.target, imports);
            collect_expr_imports(&assign.value, imports);
        }
        StmtSyntax::Match(match_stmt) => {
            collect_expr_imports(&match_stmt.value, imports);
            for arm in &match_stmt.arms {
                for statement in &arm.block.statements {
                    collect_stmt_imports(statement, imports);
                }
            }
        }
        StmtSyntax::For(for_stmt) => {
            match &for_stmt.source {
                ysa_syntax::ForSourceSyntax::Expr(expr) => collect_expr_imports(expr, imports),
                ysa_syntax::ForSourceSyntax::Range { start, end, .. } => {
                    collect_expr_imports(start, imports);
                    collect_expr_imports(end, imports);
                }
            }
            for statement in &for_stmt.body.statements {
                collect_stmt_imports(statement, imports);
            }
        }
        StmtSyntax::While(while_stmt) => {
            collect_expr_imports(&while_stmt.condition, imports);
            for statement in &while_stmt.body.statements {
                collect_stmt_imports(statement, imports);
            }
        }
        StmtSyntax::Defer(block) => {
            for statement in &block.statements {
                collect_stmt_imports(statement, imports);
            }
        }
        StmtSyntax::Give(expr) | StmtSyntax::Return(Some(expr)) | StmtSyntax::Expr(expr) => {
            collect_expr_imports(expr, imports)
        }
        StmtSyntax::Return(None) => {}
        StmtSyntax::Break(_) | StmtSyntax::Continue(_) => {}
    }
}

fn collect_place_imports(place: &PlaceSyntax, imports: &mut Vec<String>) {
    for projection in &place.projections {
        if let PlaceProjectionSyntax::Index(index, _) = projection {
            collect_expr_imports(index, imports);
        }
    }
}

fn collect_expr_imports(expr: &ExprSyntax, imports: &mut Vec<String>) {
    match expr {
        ExprSyntax::Call(callee, args) => {
            if let ExprSyntax::Builtin(name) = callee.as_ref()
                && name.name == "import"
                && let Some(ExprSyntax::String(target, _)) = args.first()
            {
                if target == "std" {
                    imports.push(standard_library_source_path());
                } else if target.starts_with('.') && target.ends_with(".ysa") {
                    imports.push(target.clone());
                }
            }
            collect_expr_imports(callee, imports);
            for arg in args {
                collect_expr_imports(arg, imports);
            }
        }
        ExprSyntax::Field(base, _) => collect_expr_imports(base, imports),
        ExprSyntax::Index(base, index, _) => {
            collect_expr_imports(base, imports);
            collect_expr_imports(index, imports);
        }
        ExprSyntax::Not(expr, _) => collect_expr_imports(expr, imports),
        ExprSyntax::TagValue(callee, value, _) => {
            collect_expr_imports(callee, imports);
            if let Some(value) = value {
                collect_expr_imports(value, imports);
            }
        }
        ExprSyntax::Try(expr, _) => collect_expr_imports(expr, imports),
        ExprSyntax::OrElse(expr, fallback, _) => {
            collect_expr_imports(expr, imports);
            collect_expr_imports(fallback, imports);
        }
        ExprSyntax::Catch { expr, block, .. } => {
            collect_expr_imports(expr, imports);
            for statement in &block.statements {
                collect_stmt_imports(statement, imports);
            }
        }
        ExprSyntax::StructValue(_, fields, _) => {
            for field in fields {
                collect_expr_imports(&field.value, imports);
            }
        }
        _ => {}
    }
}

fn source_id_by_path(db: &Database, path: &str) -> Option<SourceId> {
    db.source_id_for_path(path)
}

fn normalize_relative_import(current_path: &str, import: &str) -> String {
    let base_dir = Path::new(current_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    normalize_path(&base_dir.join(import))
}

pub(crate) fn normalize_path(path: &Path) -> String {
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
