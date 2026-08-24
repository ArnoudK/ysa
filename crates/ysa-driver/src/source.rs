use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

use ysa_db::{Database, SourceId};
use ysa_sema::{builtin_module_path, standard_library_source_path};
use ysa_syntax::{
    ExprSyntax, ItemSyntax, MatchPatternSyntax, MatchSyntax, ModuleSyntax, PlaceProjectionSyntax,
    PlaceSyntax, StmtSyntax, StructMemberSyntax, parse,
};
use ysa_target::{Target, TargetArch, TargetKind, TargetOs};

pub(crate) fn load_source_graph(
    db: &mut Database,
    path: &str,
    visited: &mut HashSet<String>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    load_source_graph_as(db, path, path, visited, target)
}

pub(crate) fn load_source_graph_with_source(
    db: &mut Database,
    path: &str,
    source: &str,
    visited: &mut HashSet<String>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    load_source_graph_source_as(db, path, path, source, visited, target)
}

pub(crate) fn load_package_source_graph(
    db: &mut Database,
    source_path: &Path,
    module_path: &str,
    visited: &mut HashSet<String>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    load_source_graph_as(
        db,
        &normalize_path(source_path),
        module_path,
        visited,
        target,
    )
}

fn load_source_graph_as(
    db: &mut Database,
    source_path: &str,
    module_path: &str,
    visited: &mut HashSet<String>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    if visited.contains(module_path) {
        return source_id_by_path(db, module_path).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("visited source `{module_path}` is missing from the source database"),
            )
        });
    }

    let source = fs::read_to_string(source_path)?;
    load_source_graph_source_as(db, source_path, module_path, &source, visited, target)
}

fn load_source_graph_source_as(
    db: &mut Database,
    source_path: &str,
    module_path: &str,
    source: &str,
    visited: &mut HashSet<String>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    let source_id = db.insert_source(module_path.to_string(), source.to_string());
    visited.insert(module_path.to_string());

    let parsed = parse(source);
    for import in collect_source_imports(&parsed.module, target) {
        if import == builtin_module_path() {
            if db.source_id_for_path(builtin_module_path()).is_none() {
                return Err(std::io::Error::other(
                    "the builtin module requires an explicit compilation target",
                ));
            }
            visited.insert(builtin_module_path().to_string());
        } else if import == standard_library_source_path() {
            load_source_graph_as(db, &import, &import, visited, target)?;
        } else {
            let import_source_path = normalize_relative_import(source_path, &import);
            let import_module_path = normalize_relative_import(module_path, &import);
            load_source_graph_as(
                db,
                &import_source_path,
                &import_module_path,
                visited,
                target,
            )?;
        }
    }

    Ok(source_id)
}

fn collect_source_imports(module: &ModuleSyntax, target: Option<Target>) -> Vec<String> {
    let mut imports = Vec::new();
    for item in &module.items {
        collect_item_imports(item, &mut imports, target);
    }
    imports
}

fn collect_item_imports(item: &ItemSyntax, imports: &mut Vec<String>, target: Option<Target>) {
    match item {
        ItemSyntax::Public { item, .. } => collect_item_imports(item, imports, target),
        ItemSyntax::Test(item) => {
            for statement in &item.body.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
        ItemSyntax::Directive(item) => collect_expr_imports(&item.expr, imports, target),
        ItemSyntax::Struct(item) => {
            for member in &item.members {
                if let StructMemberSyntax::Item(item) = member {
                    collect_item_imports(item, imports, target);
                }
            }
        }
        ItemSyntax::Const(item) => collect_expr_imports(&item.value, imports, target),
        ItemSyntax::Tag(_)
        | ItemSyntax::Union(_)
        | ItemSyntax::Flags(_)
        | ItemSyntax::Error(_)
        | ItemSyntax::Protocol(_)
        | ItemSyntax::Opaque(_) => {}
        ItemSyntax::Proc(item) => {
            for statement in &item.body.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
    }
}

fn collect_stmt_imports(statement: &StmtSyntax, imports: &mut Vec<String>, target: Option<Target>) {
    match statement {
        StmtSyntax::Binding(binding) => collect_expr_imports(&binding.value, imports, target),
        StmtSyntax::Assign(assign) => {
            collect_place_imports(&assign.target, imports, target);
            collect_expr_imports(&assign.value, imports, target);
        }
        StmtSyntax::Match(match_stmt) => {
            collect_match_imports(match_stmt, imports, target);
        }
        StmtSyntax::For(for_stmt) => {
            match &for_stmt.source {
                ysa_syntax::ForSourceSyntax::Expr(expr) => {
                    collect_expr_imports(expr, imports, target);
                }
                ysa_syntax::ForSourceSyntax::Range { start, end, .. } => {
                    collect_expr_imports(start, imports, target);
                    collect_expr_imports(end, imports, target);
                }
            }
            for statement in &for_stmt.body.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
        StmtSyntax::While(while_stmt) => {
            collect_expr_imports(&while_stmt.condition, imports, target);
            for statement in &while_stmt.body.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
        StmtSyntax::Defer { block, .. } => {
            for statement in &block.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
        StmtSyntax::Give(expr)
        | StmtSyntax::Return {
            value: Some(expr), ..
        }
        | StmtSyntax::Discard { value: expr, .. }
        | StmtSyntax::Expr(expr) => collect_expr_imports(expr, imports, target),
        StmtSyntax::Return { value: None, .. }
        | StmtSyntax::Break { .. }
        | StmtSyntax::Continue { .. }
        | StmtSyntax::Asm(_) => {}
    }
}

fn collect_place_imports(place: &PlaceSyntax, imports: &mut Vec<String>, target: Option<Target>) {
    for projection in &place.projections {
        if let PlaceProjectionSyntax::Index(index, _) = projection {
            collect_expr_imports(index, imports, target);
        }
    }
}

fn collect_expr_imports(expr: &ExprSyntax, imports: &mut Vec<String>, target: Option<Target>) {
    match expr {
        ExprSyntax::Call(callee, args) => {
            if let ExprSyntax::Builtin(name) = callee.as_ref()
                && name.name == "import"
                && let Some(ExprSyntax::String(target, _)) = args.first()
            {
                if target == "builtin" {
                    imports.push(builtin_module_path().to_string());
                } else if target == "std" {
                    imports.push(standard_library_source_path());
                } else if target.starts_with('.')
                    && Path::new(target)
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("ysa"))
                {
                    imports.push(target.clone());
                }
            }
            collect_expr_imports(callee, imports, target);
            for arg in args {
                collect_expr_imports(arg, imports, target);
            }
        }
        ExprSyntax::Field(base, _) => collect_expr_imports(base, imports, target),
        ExprSyntax::Index(base, index, _) => {
            collect_expr_imports(base, imports, target);
            collect_expr_imports(index, imports, target);
        }
        ExprSyntax::Not(expr, _) | ExprSyntax::Try(expr, _) => {
            collect_expr_imports(expr, imports, target);
        }
        ExprSyntax::TagValue(callee, value, _) => {
            collect_expr_imports(callee, imports, target);
            if let Some(value) = value {
                collect_expr_imports(value, imports, target);
            }
        }
        ExprSyntax::OrElse(expr, fallback, _) => {
            collect_expr_imports(expr, imports, target);
            collect_expr_imports(fallback, imports, target);
        }
        ExprSyntax::Catch { expr, block, .. } => {
            collect_expr_imports(expr, imports, target);
            for statement in &block.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
        ExprSyntax::StructValue(_, fields, _) => {
            for field in fields {
                collect_expr_imports(&field.value, imports, target);
            }
        }
        _ => {}
    }
}

fn collect_match_imports(
    match_stmt: &MatchSyntax,
    imports: &mut Vec<String>,
    target: Option<Target>,
) {
    collect_expr_imports(&match_stmt.value, imports, target);
    let selected_target_member =
        target.and_then(|target| target_member_value(&match_stmt.value, target));
    if let Some(selected) = selected_target_member {
        if let Some(arm) = match_stmt
            .arms
            .iter()
            .find(|arm| target_pattern_matches(&arm.pattern, selected))
        {
            for statement in &arm.block.statements {
                collect_stmt_imports(statement, imports, target);
            }
        }
        return;
    }
    for arm in &match_stmt.arms {
        for statement in &arm.block.statements {
            collect_stmt_imports(statement, imports, target);
        }
    }
}

#[derive(Clone, Copy)]
enum TargetMemberValue {
    Kind(TargetKind),
    Arch(TargetArch),
    Os(TargetOs),
}

fn target_member_value(expr: &ExprSyntax, target: Target) -> Option<TargetMemberValue> {
    let ExprSyntax::Field(base, field) = expr else {
        return None;
    };
    if let ExprSyntax::Field(module, target_field) = base.as_ref()
        && target_field.name == "target"
        && let ExprSyntax::Name(module) = module.as_ref()
        && module.name == "builtin"
    {
        return match field.name.as_str() {
            "kind" => Some(TargetMemberValue::Kind(target.kind())),
            "arch" => Some(TargetMemberValue::Arch(target.arch())),
            "os" => Some(TargetMemberValue::Os(target.os())),
            _ => None,
        };
    }
    None
}

fn target_pattern_matches(pattern: &MatchPatternSyntax, selected: TargetMemberValue) -> bool {
    match pattern {
        MatchPatternSyntax::Wildcard(_) => true,
        MatchPatternSyntax::TagVariant { name, .. } => match selected {
            TargetMemberValue::Kind(TargetKind::Native) => name == "native",
            TargetMemberValue::Kind(TargetKind::JavaScript) => name == "javascript",
            TargetMemberValue::Arch(TargetArch::None) | TargetMemberValue::Os(TargetOs::None) => {
                name == "none"
            }
            TargetMemberValue::Arch(TargetArch::X86_64) => name == "x86_64",
            TargetMemberValue::Arch(TargetArch::Aarch64) => name == "aarch64",
            TargetMemberValue::Os(TargetOs::Linux) => name == "linux",
        },
        _ => false,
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
                let trailing_component = normalized.components().next_back();
                match trailing_component {
                    Some(Component::Normal(_)) => {
                        normalized.pop();
                    }
                    Some(Component::ParentDir) | None if !normalized.has_root() => {
                        normalized.push("..");
                    }
                    Some(
                        Component::Prefix(_)
                        | Component::RootDir
                        | Component::CurDir
                        | Component::ParentDir,
                    )
                    | None => {}
                }
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir => normalized.push("/"),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;
    use std::time::{SystemTime, UNIX_EPOCH};

    trait Required<T> {
        fn required(self) -> T;
    }

    impl<T> Required<T> for Option<T> {
        fn required(self) -> T {
            let Some(value) = self else {
                panic!("test expected a value");
            };
            value
        }
    }

    impl<T, E: Debug> Required<T> for Result<T, E> {
        fn required(self) -> T {
            match self {
                Ok(value) => value,
                Err(error) => panic!("test operation failed: {error:?}"),
            }
        }
    }

    #[test]
    fn target_match_import_discovery_keeps_only_selected_os_arm() {
        let parsed = parse(
            r#"
            builtin :: @import("builtin")

            main :: proc() void {
                match builtin.target.os {
                    .linux {
                        linux :: @import("./linux.ysa")
                    }
                    _ {
                        other :: @import("./other.ysa")
                    }
                }
            }
            "#,
        );

        assert_eq!(
            collect_source_imports(&parsed.module, Some(Target::LINUX_X86_64)),
            vec![builtin_module_path(), "./linux.ysa"]
        );
    }

    #[test]
    fn targetless_match_import_discovery_keeps_all_arms() {
        let parsed = parse(
            r#"
            builtin :: @import("builtin")

            main :: proc() void {
                match builtin.target.arch {
                    .x86_64 {
                        x86 :: @import("./x86.ysa")
                    }
                    .aarch64 {
                        arm :: @import("./arm.ysa")
                    }
                }
            }
            "#,
        );

        assert_eq!(
            collect_source_imports(&parsed.module, None),
            vec![builtin_module_path(), "./x86.ysa", "./arm.ysa"]
        );
    }

    #[test]
    fn load_source_graph_does_not_read_inactive_target_import() {
        let dir = std::env::temp_dir().join(format!(
            "ysa-target-import-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).required();
        let root = dir.join("main.ysa");
        let linux = dir.join("linux.ysa");
        fs::write(
            &root,
            r#"
            builtin :: @import("builtin")

            main :: proc() void {
                match builtin.target.os {
                    .linux {
                        linux :: @import("./linux.ysa")
                    }
                    _ {
                        missing :: @import("./missing.ysa")
                    }
                }
            }
            "#,
        )
        .required();
        fs::write(&linux, "linux_value :: 1").required();

        let mut db = Database::new();
        db.set_target(Target::LINUX_X86_64);
        let mut visited = HashSet::new();
        load_source_graph(
            &mut db,
            root.to_str().required(),
            &mut visited,
            Some(Target::LINUX_X86_64),
        )
        .required();

        assert!(db.source_id_for_path(root.to_str().required()).is_some());
        assert!(db.source_id_for_path(linux.to_str().required()).is_some());
        assert!(
            db.source_id_for_path(dir.join("missing.ysa").to_str().required())
                .is_none()
        );
    }

    #[test]
    fn normalize_path_preserves_leading_relative_parents() {
        assert_eq!(
            normalize_path(Path::new("../../src/main.ysa")),
            "../../src/main.ysa"
        );
    }

    #[test]
    fn normalize_path_does_not_escape_an_absolute_root() {
        assert_eq!(
            normalize_path(Path::new("/../../src/main.ysa")),
            "/src/main.ysa"
        );
    }
}
