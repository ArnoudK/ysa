//! Source graph loading shared by compiler and editor clients.

use std::{collections::HashSet, fs, path::Path};

use crate::{Database, SourceId};
use ysa_sema::{builtin_module_path, standard_library_source_path};
use ysa_syntax::{ExprSyntax, MatchPatternSyntax, ModuleSyntax, StmtSyntax};
use ysa_target::{Target, TargetArch, TargetKind, TargetOs};

/// Loads a source graph while preserving existing editor buffers.
///
/// # Errors
/// Returns an I/O error when an active source cannot be read.
pub fn load_source_graph<S: std::hash::BuildHasher>(
    db: &mut Database,
    path: &str,
    visited: &mut HashSet<String, S>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    load_source_graph_as(db, path, path, visited, target)
}

/// Loads a source graph while preserving existing editor buffers.
///
/// # Errors
/// Returns an I/O error when an active source cannot be read.
pub fn load_test_source_graph<S: std::hash::BuildHasher>(
    db: &mut Database,
    path: &str,
    source: &str,
    test_name: &str,
    visited: &mut HashSet<String, S>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    load_source_graph_source_as(db, path, path, source, Some(test_name), visited, target)
}

/// Loads a source graph while preserving existing editor buffers.
///
/// # Errors
/// Returns an I/O error when an active source cannot be read.
pub fn load_package_source_graph<S: std::hash::BuildHasher>(
    db: &mut Database,
    source_path: &Path,
    module_path: &str,
    visited: &mut HashSet<String, S>,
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

fn load_source_graph_as<S: std::hash::BuildHasher>(
    db: &mut Database,
    source_path: &str,
    module_path: &str,
    visited: &mut HashSet<String, S>,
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

    let source = match db.source_id_for_origin(source_path) {
        Some(id) => db.source(id).text,
        None => fs::read_to_string(source_path).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("failed to read source `{source_path}`: {error}"),
            )
        })?,
    };
    load_source_graph_source_as(db, source_path, module_path, &source, None, visited, target)
}

fn load_source_graph_source_as<S: std::hash::BuildHasher>(
    db: &mut Database,
    source_path: &str,
    module_path: &str,
    source: &str,
    test_name: Option<&str>,
    visited: &mut HashSet<String, S>,
    target: Option<Target>,
) -> Result<SourceId, std::io::Error> {
    let source_id = match db.source_id_for_path(module_path) {
        Some(id) => {
            if db.source(id).text != source {
                db.update_source(id, source);
            }
            id
        }
        None => db.insert_source(module_path.to_string(), source.to_string()),
    };
    db.set_source_origin(source_id, source_path);
    visited.insert(module_path.to_string());

    if let Some(name) = test_name {
        db.set_test_entry(source_id, name.to_owned());
    }
    let parsed = db.parse(source_id);
    for import in collect_source_imports(&parsed.value, target) {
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
    use ysa_syntax::syntax_visit::SyntaxVisitor;
    let mut visitor = ImportCollector {
        imports: Vec::new(),
        target,
    };
    visitor.visit_module(module);
    visitor.imports
}

struct ImportCollector {
    imports: Vec<String>,
    target: Option<Target>,
}

impl<'a> ysa_syntax::syntax_visit::SyntaxVisitor<'a> for ImportCollector {
    fn visit_stmt(&mut self, statement: &'a StmtSyntax) {
        if let StmtSyntax::Match(statement) = statement
            && let Some(selected) = self
                .target
                .and_then(|target| target_member_value(&statement.value, target))
        {
            self.visit_expr(&statement.value);
            for arm in statement
                .arms
                .iter()
                .filter(|arm| target_pattern_matches(&arm.pattern, selected))
            {
                if let Some(guard) = &arm.guard {
                    self.visit_expr(guard);
                }
                ysa_syntax::syntax_visit::walk_block(self, &arm.block);
                // A guarded arm can fail, so later matching arms remain possible.
                if arm.guard.is_none() {
                    break;
                }
            }
            return;
        }
        ysa_syntax::syntax_visit::walk_stmt(self, statement);
    }

    fn visit_expr(&mut self, expr: &'a ExprSyntax) {
        if let ExprSyntax::Call(callee, _, _) = expr
            && let ExprSyntax::Builtin(name) = callee.as_ref()
            && name.kind == ysa_syntax::BuiltinKind::CreateGc
        {
            self.imports.push(builtin_module_path().to_owned());
        }
        if let ExprSyntax::Call(callee, args, _) = expr
            && let ExprSyntax::Builtin(name) = callee.as_ref()
            && name.kind == ysa_syntax::BuiltinKind::Import
            && let [ExprSyntax::String(path, _)] = args.as_slice()
        {
            if path == "builtin" {
                self.imports.push(builtin_module_path().to_owned());
            } else if path == "std" {
                self.imports.push(standard_library_source_path());
            } else if path.starts_with('.')
                && Path::new(path)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("ysa"))
            {
                self.imports.push(path.clone());
            }
        }
        ysa_syntax::syntax_visit::walk_expr(self, expr);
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
            TargetMemberValue::Os(TargetOs::Windows) => name == "windows",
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

pub use crate::project::normalize_path;

impl Database {
    /// Returns the physical source path behind a package import identity.
    #[must_use]
    pub fn source_origin_path(&self, source_id: SourceId) -> String {
        self.lookup_source(source_id).origin_path(self)
    }

    /// Resolves a canonical module path or a physical diagnostic path.
    #[must_use]
    pub fn source_id_for_origin(&self, path: &str) -> Option<SourceId> {
        self.source_programs.id_for_origin(path)
    }

    pub(super) fn load_standard_library_sources(&mut self) -> std::io::Result<()> {
        self.load_source_tree_from_disk(&standard_library_source_path())
    }

    pub(super) fn load_source_tree_from_disk(&mut self, path: &str) -> std::io::Result<()> {
        load_source_graph(self, path, &mut HashSet::new(), self.target).map(|_| ())
    }

    pub(super) fn load_source_imports_from_disk(
        &mut self,
        source_id: SourceId,
    ) -> std::io::Result<()> {
        let source = self.lookup_source(source_id);
        load_source_graph_as(
            self,
            &source.origin_path(self),
            &source.path(self),
            &mut HashSet::new(),
            self.target,
        )
        .map(|_| ())
    }

    fn set_source_origin(&mut self, source_id: SourceId, path: &str) {
        use salsa::Setter;
        let source = self.lookup_source(source_id);
        if source.origin_path(self) != path {
            source.set_origin_path(self).to(path.to_owned());
            self.source_programs.set_origin(path.to_owned(), source_id);
            self.bump_source_catalog();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Debug;
    use std::time::{SystemTime, UNIX_EPOCH};
    use ysa_syntax::parse;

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
    fn import_discovery_respects_targets_guards_and_first_unguarded_match() {
        let parsed = parse(
            r#"
            builtin :: @import("builtin")
            main :: proc() void {
                match builtin.target.os {
                    .windows => { _ = @import("./windows.ysa") }
                    .linux if @import("./guard.ysa").enabled() => { _ = @import("./first.ysa") }
                    .linux => { _ = @import("./second.ysa") }
                    _ => { _ = @import("./other.ysa") }
                }
            }
        "#,
        );
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        for (target, expected) in [
            (
                Some(Target::LINUX_X86_64),
                &["./guard.ysa", "./first.ysa", "./second.ysa"][..],
            ),
            (Some(Target::WINDOWS_X86_64), &["./windows.ysa"]),
            (Some(Target::JAVASCRIPT), &["./other.ysa"]),
            (
                None,
                &[
                    "./windows.ysa",
                    "./guard.ysa",
                    "./first.ysa",
                    "./second.ysa",
                    "./other.ysa",
                ],
            ),
        ] {
            let mut imports = vec![builtin_module_path()];
            imports.extend_from_slice(expected);
            assert_eq!(
                collect_source_imports(&parsed.module, target),
                imports,
                "{target:?}"
            );
        }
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
                    .linux => {
                        linux :: @import("./linux.ysa")
                    }
                    _ => {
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
        let source = load_source_graph(
            &mut db,
            root.to_str().required(),
            &mut visited,
            Some(Target::LINUX_X86_64),
        )
        .required();
        assert!(db.parse(source).diagnostics.is_empty());
        assert!(db.source_id_for_path(linux.to_str().required()).is_some());
        assert!(
            db.source_id_for_path(dir.join("missing.ysa").to_str().required())
                .is_none()
        );
        fs::remove_dir_all(dir).required();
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
