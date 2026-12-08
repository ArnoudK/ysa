use super::{Database, RequiredOption};
use crate::{BuildChecks, LspWorkspace};
use std::{error::Error, fs};

#[test]
fn source_width_counts_unicode_tabs_and_crlf_and_locates_excess() {
    let mut db = Database::new();
    let text = "; 🐯ab\r\n\t; x\n;1234\n";
    let root = db.insert_source("width.ysa", text);
    db.set_build_checks(
        root,
        BuildChecks {
            max_line_width: Some(4),
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.source_check_diagnostics(root);
    assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    for (diagnostic, (excess, columns)) in diagnostics.iter().zip([("b", 5), ("; x", 7), ("4", 5)])
    {
        let span = diagnostic.span.required();
        assert_eq!(&text[span.start..span.end], excess);
        assert!(diagnostic.message.contains(&format!("{columns} columns")));
        assert_eq!(diagnostic.source_path.as_deref(), Some("width.ysa"));
    }
    db.set_build_checks(
        root,
        BuildChecks {
            max_line_width: Some(7),
            ..BuildChecks::default()
        },
    );
    assert!(db.source_check_diagnostics(root).is_empty());
    db.update_source(root, ";1234567");
    assert_eq!(db.source_check_diagnostics(root).len(), 1);
    db.set_build_checks(root, BuildChecks::default());
    assert!(db.source_check_diagnostics(root).is_empty());
}

#[test]
fn body_limit_uses_braces_and_retains_unselected_tests() {
    let mut db = Database::new();
    let text = "unused :: proc(\n    value: i32,\n) void {\n    ; a comment with }\n\n}\ntest \"first\" {\n    ; comment\n}\ntest \"second\" {}";
    let root = db.insert_source("body.ysa", text);
    assert!(db.parse(root).diagnostics.is_empty());
    db.set_build_checks(
        root,
        BuildChecks {
            max_function_body_length: Some(3),
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.source_check_diagnostics(root);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(diagnostics[0].message.contains("`unused` has 4 lines"));
    let span = diagnostics[0].span.required();
    assert_eq!(
        &text[span.start..span.end],
        "{\n    ; a comment with }\n\n}"
    );
    db.set_build_checks(
        root,
        BuildChecks {
            max_function_body_length: Some(2),
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.source_check_diagnostics(root);
    assert_eq!(diagnostics.len(), 2);
    db.set_test_entry(root, "second".into());
    assert_eq!(db.source_check_diagnostics(root), diagnostics);
}

#[test]
fn body_limit_checks_uninstantiated_methods_and_ignores_protocol_signatures() {
    let mut db = Database::new();
    let root = db.insert_source("generic.ysa", "Factory :: comptime proc(T: type) type { return struct { field: Wrapped(struct { method :: proc(self: @This()) void {\n; comment\n} }) } }\nInterface :: protocol { method :: proc(self: @This()) void }");
    assert!(db.parse(root).diagnostics.is_empty());
    db.set_build_checks(
        root,
        BuildChecks {
            max_function_body_length: Some(2),
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.source_check_diagnostics(root);
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("`Factory` has 3 lines"))
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("`method` has 3 lines"))
    );
}

#[test]
fn source_limits_follow_guard_imports_and_use_each_packages_own_limits() {
    let mut db = Database::new();
    let root = db.insert_source(
        "main.ysa",
        "dep :: @import(\"dep\")\nmain :: proc() void { match true { _ if @import(\"./local.ysa\").ready() => {} } }",
    );
    let local = db.insert_source(
        "local.ysa",
        "pub ready :: proc() bool {\nvalue : usize = 0\n; comment\nwhile false { while false {} }\nreturn true\n}",
    );
    let mut roots = ysa_sema::ModuleRoots::new(db.module_roots().std().clone());
    assert_eq!(
        roots.add_package("dep", std::path::Path::new("dep/lib.ysa")),
        Ok(())
    );
    let dep_module = roots.package_module_path("dep");
    db.set_module_roots(roots);
    let dep = db.insert_source(
        dep_module.unwrap_or_else(|| panic!("package `dep` is registered")),
        format!("; {}", "x".repeat(100)),
    );
    for source in [root, local, dep] {
        assert!(db.parse(source).diagnostics.is_empty());
    }
    db.set_build_checks(
        root,
        BuildChecks {
            max_function_body_length: Some(4),
            max_line_width: Some(100),
            max_nesting: Some(1),
            require_fixed_width_integers: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.source_check_diagnostics(root);
    assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    for (diagnostic, check) in diagnostics.iter().zip([
        "max_function_body_length",
        "require_fixed_width_integers",
        "max_nesting",
    ]) {
        assert_eq!(diagnostic.source_path.as_deref(), Some("local.ysa"));
        assert!(diagnostic.message.contains(check), "{diagnostic:?}");
    }
    db.set_package_checks(
        dep,
        BuildChecks {
            max_line_width: Some(80),
            ..BuildChecks::default()
        },
        Some("dep".into()),
    );
    assert_eq!(db.source_check_diagnostics(root).len(), 4);
    db.update_source(local, "pub ready :: proc() bool { return true }");
    assert_eq!(db.source_check_diagnostics(root).len(), 1);
    // A disabled root policy cannot disable the dependency's own source limits.
    db.set_build_checks(root, BuildChecks::default());
    assert_eq!(db.source_check_diagnostics(root).len(), 1);
}

#[test]
fn source_limits_are_reported_with_type_errors() {
    let mut db = Database::new();
    let root = db.insert_source(
        "bad.ysa",
        "main :: proc() Missing {\n    while false {}\n    value : usize = 0\n    return 0\n}",
    );
    db.set_build_checks(
        root,
        BuildChecks {
            max_function_body_length: Some(1),
            max_line_width: Some(22),
            max_nesting: Some(0),
            require_fixed_width_integers: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.full_diagnostics(root);
    for message in [
        "max_function_body_length",
        "max_line_width",
        "max_nesting",
        "require_fixed_width_integers",
        "Missing",
    ] {
        assert!(
            diagnostics.iter().any(|d| d.message.contains(message)
                && d.span.is_some()
                && d.source_path.as_deref() == Some("bad.ysa")),
            "missing {message}: {diagnostics:?}"
        );
    }
    db.update_source(root, "main :: proc() void {}");
    assert!(db.full_diagnostics(root).is_empty());
}

#[test]
fn editor_updates_source_limits_and_reports_git_policy_from_unsaved_scripts()
-> Result<(), Box<dyn Error>> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let directory =
        std::env::temp_dir().join(format!("ysa-source-limits-{}-{nonce}", std::process::id()));
    fs::create_dir_all(directory.join("src"))?;
    let main = directory
        .join("src/main.ysa")
        .to_string_lossy()
        .into_owned();
    let script_path = directory.join("build.ysa").to_string_lossy().into_owned();
    let script = "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    graph.checks.max_line_width = Some(80)\n    graph.checks.max_function_body_length = Some(12)\n    return graph\n}";
    fs::write(&script_path, script)?;
    let mut workspace = LspWorkspace::new()?;
    workspace.open_document(
        &main,
        format!("main :: proc() void {{}}\n; {}", "x".repeat(80)),
    );
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(diagnostics[0].message.contains("82 columns"));
    workspace.open_document(&script_path, script.replace("Some(80)", "None"));
    assert!(
        workspace
            .located_full_diagnostics(&main)
            .required()
            .is_empty()
    );
    workspace.change_document(&script_path, script.replace("graph.checks.max_line_width = Some(80)", "graph.checks.no_external_dependencies = true").replace("return graph", "graph.dependencies = [std.build.gitDependency(\"dep\", \"invalid\", \"bad\")]\n    return graph"));
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("Git dependency `dep` is forbidden")
                && d.source_path.as_deref() == Some(script_path.as_str())),
        "{diagnostics:?}"
    );
    fs::remove_dir_all(directory)?;
    Ok(())
}
