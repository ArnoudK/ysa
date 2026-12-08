use super::{Database, RequiredOption};
use crate::{BuildChecks, LspWorkspace};
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const RECURSIVE: &str =
    "visit :: proc() i32 { return visit() }\nmain :: proc() i32 { return visit() }";

fn script(enabled: bool) -> String {
    format!(
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {{\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    graph.checks.forbid_recursion = {enabled}\n    return graph\n}}"
    )
}

#[test]
fn assertion_conditions_follow_calls_and_keep_original_locations() {
    let mut db = Database::new();
    let main = "lib :: @import(\"./lib.ysa\")\nmain :: proc() void {\n    number : mut i32 = 0\n    @assert(lib.read(1))\n    @assert(lib.change(^number))\n}";
    let helper = "pub read :: proc(value: i32) bool { return value > 0 }\npub change :: proc(value: ^mut i32) bool { return change_inner(value) }\nchange_inner :: proc(value: ^mut i32) bool {\n    value^ = 1\n    return true\n}";
    let root = db.insert_source("src/main.ysa", main);
    db.insert_source("src/lib.ysa", helper);
    let diagnostics = db.mir_diagnostics(root);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.source_path.as_deref(), Some("src/main.ysa"));
    assert_eq!(
        &main[diagnostic.span.required().start..diagnostic.span.required().end],
        "lib.change(^number)"
    );
    assert!(
        diagnostic.message.contains("writes through a reference"),
        "{diagnostic:?}"
    );
    assert!(
        diagnostic.message.contains("change_inner"),
        "{diagnostic:?}"
    );
    assert_eq!(diagnostics, db.full_diagnostics(root));
}

#[test]
fn assertion_conditions_reject_unknown_and_volatile_effects_but_allow_atomic_reads() {
    let cases = [
        (
            "abs :: @extern(.c, \"abs\", proc(value: i32) i32)\nmain :: proc() void { @assert(abs(1) > 0) }",
            Some("native call with unknown effects"),
        ),
        (
            "main :: proc() void {\n    value : bool = true\n    p : ^bool = ^value\n    @assert(@volatileLoad(p))\n}",
            Some("reads volatile state"),
        ),
        (
            "main :: proc() void {\n    value : @atomic(bool) = @atomicInit(bool, true)\n    @assert(@atomicLoad(^value, .acquire))\n}",
            None,
        ),
    ];
    for (source, expected) in cases {
        let mut db = Database::new();
        let root = db.insert_source("main.ysa", source);
        let diagnostics = db.mir_diagnostics(root);
        match expected {
            Some(reason) => assert!(
                diagnostics
                    .iter()
                    .any(|d| d.message.contains(reason) && d.span.is_some()),
                "{diagnostics:?}"
            ),
            None => assert!(diagnostics.is_empty(), "{diagnostics:?}"),
        }
    }
}

fn project() -> Result<PathBuf, Box<dyn Error>> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!("ysa-policy-{}-{nonce}", std::process::id()));
    fs::create_dir_all(path.join("src"))?;
    fs::write(path.join("build.ysa"), script(true))?;
    fs::write(path.join("src/main.ysa"), RECURSIVE)?;
    Ok(path)
}

#[test]
fn recursion_checks_invalidate_without_rebuilding_runtime_effects() {
    let mut db = Database::new();
    let root = db.insert_source("main.ysa", RECURSIVE);
    assert!(db.mir_diagnostics(root).is_empty());
    let effects = db.runtime_effects(root);
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.mir_diagnostics(root);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("recursive cycle")
                && d.span.is_some()
                && d.source_path.as_deref() == Some("main.ysa")),
        "{diagnostics:?}"
    );
    assert_eq!(diagnostics, db.full_diagnostics(root));
    assert!(std::sync::Arc::ptr_eq(&effects, &db.runtime_effects(root)));
    db.set_build_checks(root, BuildChecks::default());
    assert!(db.mir_diagnostics(root).is_empty());
}

#[test]
fn recursion_checks_report_mutual_imported_calls_at_original_spans() {
    let mut db = Database::new();
    let root = db.insert_source(
        "src/main.ysa",
        "lib :: @import(\"./lib.ysa\")\nmain :: proc() i32 { return lib.first() }",
    );
    let helper =
        "pub first :: proc() i32 { return second() }\nsecond :: proc() i32 { return first() }";
    let helper_id = db.insert_source("src/lib.ysa", helper);
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.check_diagnostics(root);
    assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
    for diagnostic in &diagnostics {
        assert_eq!(diagnostic.source_path.as_deref(), Some("src/lib.ysa"));
        let span = diagnostic.span.required();
        assert!(matches!(
            &helper[span.start..span.end],
            "first()" | "second()"
        ));
    }
    db.update_source(helper_id, "pub first :: proc() i32 { return 0 }");
    assert!(db.check_diagnostics(root).is_empty());
}

#[test]
fn recursion_checks_reject_unknown_calls_and_locate_only_global_assembly() {
    let mut db = Database::new();
    let root = db.insert_source(
        "main.ysa",
        "@globalAsm([\".text\"])\nmain :: proc() i32 { return 0 }",
    );
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.check_diagnostics(root);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(diagnostics[0].message.contains("global assembly"));
    assert_eq!(diagnostics[0].span.required().start, 12);
}

#[test]
fn recursion_checks_reject_native_and_unresolved_procedure_calls() {
    for (text, boundary) in [
        (
            "abs :: @extern(.c, \"abs\", proc(value: i32) i32)\nmain :: proc() i32 { return abs(1) }",
            "native call",
        ),
        (
            "invoke :: proc(slot: ^proc(arg: i32) i32) i32 {\n    callback :: slot^\n    return callback(42)\n}\nidentity :: proc(value: i32) i32 { return value }\nmain :: proc() i32 {\n    callback : proc(arg: i32) i32 = identity\n    return invoke(^callback)\n}",
            "procedure-pointer call",
        ),
    ] {
        let mut db = Database::new();
        let root = db.insert_source("main.ysa", text);
        db.set_build_checks(
            root,
            BuildChecks {
                forbid_recursion: true,
                ..BuildChecks::default()
            },
        );
        let diagnostics = db.check_diagnostics(root);
        assert!(
            diagnostics.iter().any(|d| d.message.contains(boundary)
                && d.message.contains("cannot prove")
                && d.span.is_some()),
            "{diagnostics:?}"
        );
    }
}

#[test]
fn recursion_checks_accept_declared_external_and_assembly_contracts() {
    for text in [
        "main :: proc() i32 { return 0 }\nabs :: @extern(.c, \"abs\", proc(value: i32) i32, .non_recursive)",
        "main :: proc() void { @asm([\"nop\"], [], [], [.non_recursive]) }",
        "@globalAsm([\".text\"], [.non_recursive])\nmain :: proc() i32 { return 0 }",
        r#"native :: @extern(.c, "native", proc(entry: proc() void) void, .non_recursive, @callbackBorrowed("entry"))
            finish :: proc() void {} main :: proc() void { native(finish) }"#,
        r#"native :: @extern(.c, "native", proc(entry: proc() void) void, @callbackRetained("entry"), .non_recursive)
            finish :: proc() void {} main :: proc() void { native(finish) }"#,
    ] {
        let mut db = Database::new();
        let root = db.insert_source("main.ysa", text);
        db.set_build_checks(
            root,
            BuildChecks {
                forbid_recursion: true,
                ..BuildChecks::default()
            },
        );
        let diagnostics = db.check_diagnostics(root);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}

#[test]
fn recursion_checks_report_the_missing_contract_option() {
    let cases = [
        (
            "abs :: @extern(.c, \"abs\", proc(value: i32) i32)\nmain :: proc() i32 { return abs(1) }",
            "a native call without a `.non_recursive` contract",
        ),
        (
            "main :: proc() void { @asm([\"nop\"], [], []) }",
            "inline assembly without a `.non_recursive` contract",
        ),
    ];
    for (text, reason) in cases {
        let mut db = Database::new();
        let root = db.insert_source("main.ysa", text);
        db.set_build_checks(
            root,
            BuildChecks {
                forbid_recursion: true,
                ..BuildChecks::default()
            },
        );
        let diagnostics = db.check_diagnostics(root);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.contains("checks.forbid_recursion")
                    && d.message.contains(reason)
                    && d.span.is_some()),
            "{diagnostics:?}"
        );
    }
}

#[test]
fn trusted_contracts_do_not_settle_assertion_effects() {
    // A contract settles the call stack only. The boundary's other effects
    // remain unknown, so an assertion condition still rejects the call.
    let mut db = Database::new();
    let root = db.insert_source(
        "main.ysa",
        "abs :: @extern(.c, \"abs\", proc(value: i32) i32, .non_recursive)\nmain :: proc() void { @assert(abs(1) > 0) }",
    );
    let diagnostics = db.mir_diagnostics(root);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("native call with unknown effects")),
        "{diagnostics:?}"
    );
}

#[test]
fn recursion_checks_accept_the_contracted_standard_library() -> Result<(), Box<dyn Error>> {
    // The check covers runtime code including imports. The standard library
    // reaches the kernel through inline assembly, so every wrapper must carry
    // a contract for a project to enable the check at all.
    let (mut db, root) = Database::from_source(
        "main.ysa",
        "std :: @import(\"std\")\nmain :: proc() i32 { return std.platform.linux.file.close(-1) }",
    )?;
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.check_diagnostics(root);
    assert!(
        diagnostics.is_empty(),
        "the standard library declares its kernel boundaries: {diagnostics:?}"
    );
    Ok(())
}

#[test]
fn editor_checks_calls_inside_declaration_tests() -> Result<(), Box<dyn Error>> {
    let path = project()?;
    let tests = path.join("src/tests.ysa").to_string_lossy().into_owned();
    let mut workspace = LspWorkspace::new()?;
    workspace.open_document(
        &tests,
        "abs :: @extern(.c, \"abs\", proc(value: i32) i32)\ntest \"native\" { _ = abs(1) }",
    );
    let diagnostics = workspace.located_full_diagnostics(&tests).required();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("native call")),
        "{diagnostics:?}"
    );
    let id = workspace.source_id_for_path(&tests).required();
    assert_eq!(workspace.database().selected_test_name(id), None);
    fs::remove_dir_all(path)?;
    Ok(())
}

#[test]
fn recursion_in_generated_methods_retains_the_definition_source() {
    let mut db = Database::new();
    let root = db.insert_source("src/main.ysa", "lib :: @import(\"./lib.ysa\")\nmain :: proc() void {\n    box : lib.Box(i32) = lib.Box(i32).{value: 1}\n    box.visit()\n}");
    db.insert_source("src/lib.ysa", "pub Box :: comptime proc(T: type) type { return struct { value: T, visit :: proc(self: @This()) void { self.visit() } } }");
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.check_diagnostics(root);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("recursive cycle")
                && d.source_path.as_deref() == Some("src/lib.ysa")),
        "{diagnostics:?}"
    );
}

#[test]
fn editor_uses_unsaved_build_settings_and_reports_invalid_settings() -> Result<(), Box<dyn Error>> {
    let path = project()?;
    let main = path.join("src/main.ysa").to_string_lossy().into_owned();
    let build = path.join("build.ysa").to_string_lossy().into_owned();
    let mut workspace = LspWorkspace::new()?;
    workspace.open_document(&main, RECURSIVE);
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("recursive cycle")),
        "{diagnostics:?}"
    );
    workspace.open_document(&build, script(false));
    assert!(
        workspace
            .located_full_diagnostics(&main)
            .required()
            .is_empty()
    );
    workspace.change_document(&build, script(true));
    assert!(
        workspace
            .located_full_diagnostics(&main)
            .required()
            .iter()
            .any(|d| d.message.contains("recursive cycle"))
    );
    workspace.change_document(
        &build,
        script(true).replace("forbid_recursion = true", "forbid_recursion = 1"),
    );
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("bool")
                && d.source_path.as_deref() == Some(build.as_str())),
        "{diagnostics:?}"
    );
    fs::remove_dir_all(path)?;
    Ok(())
}

#[test]
fn editor_loads_package_dependencies_for_policy_checks() -> Result<(), Box<dyn Error>> {
    let path = project()?;
    fs::create_dir_all(path.join("dep/src"))?;
    fs::write(
        path.join("dep/build.ysa"),
        script(false).replace(
            "return graph",
            "graph.name = \"dep\"\n    graph.executables = []\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))\n    return graph",
        ),
    )?;
    fs::write(
        path.join("dep/src/lib.ysa"),
        "pub visit :: proc() i32 { return visit() }",
    )?;
    fs::write(
        path.join("build.ysa"),
        script(true).replace(
            "return graph",
            "graph.dependencies = [std.build.pathDependency(\"dep\", \"dep\")]\n    return graph",
        ),
    )?;
    let main = path.join("src/main.ysa").to_string_lossy().into_owned();
    let mut workspace = LspWorkspace::new()?;
    workspace.open_document(
        &main,
        "dep :: @import(\"dep\")\nmain :: proc() i32 { return dep.visit() }",
    );
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    let dependency = path.join("dep/src/lib.ysa").to_string_lossy().into_owned();
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("recursive cycle")
                && d.source_path.as_deref() == Some(dependency.as_str())),
        "{diagnostics:?}"
    );
    fs::create_dir_all(path.join("replacement/src"))?;
    fs::copy(
        path.join("dep/build.ysa"),
        path.join("replacement/build.ysa"),
    )?;
    fs::write(
        path.join("replacement/src/lib.ysa"),
        "pub visit :: proc() i32 { return 0 }",
    )?;
    let build = path.join("build.ysa").to_string_lossy().into_owned();
    let replacement =
        fs::read_to_string(&build)?.replace("\"dep\", \"dep\"", "\"dep\", \"replacement\"");
    workspace.open_document(&build, replacement);
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    workspace.change_document(&build, script(true));
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert!(
        !diagnostics.is_empty(),
        "a removed dependency must not remain available"
    );
    fs::remove_dir_all(path)?;
    Ok(())
}

#[test]
fn editor_reloads_closed_build_scripts_after_disk_changes() -> Result<(), Box<dyn Error>> {
    let path = project()?;
    let main = path.join("src/main.ysa").to_string_lossy().into_owned();
    let mut workspace = LspWorkspace::new()?;
    workspace.open_document(&main, RECURSIVE);
    fs::write(path.join("build.ysa"), script(false))?;
    workspace.refresh_disk_sources();
    assert!(
        workspace
            .located_full_diagnostics(&main)
            .required()
            .is_empty()
    );
    fs::write(path.join("build.ysa"), "build ::")?;
    workspace.refresh_disk_sources();
    assert!(
        !workspace
            .located_full_diagnostics(&main)
            .required()
            .is_empty()
    );
    fs::remove_dir_all(path)?;
    Ok(())
}

#[test]
fn editor_does_not_keep_deleted_imports_available() -> Result<(), Box<dyn Error>> {
    let path = project()?;
    let main = path.join("src/main.ysa").to_string_lossy().into_owned();
    let helper = path.join("src/helper.ysa");
    fs::write(&helper, "pub visit :: proc() i32 { return 0 }")?;
    let mut workspace = LspWorkspace::new()?;
    workspace.open_document(
        &main,
        "helper :: @import(\"./helper.ysa\")\nmain :: proc() i32 { return helper.visit() }",
    );
    assert!(
        workspace
            .located_full_diagnostics(&main)
            .required()
            .is_empty()
    );
    fs::remove_file(helper)?;
    workspace.refresh_disk_sources();
    let diagnostics = workspace.located_full_diagnostics(&main).required();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("failed to read source")),
        "{diagnostics:?}"
    );
    fs::remove_dir_all(path)?;
    Ok(())
}

#[test]
fn standard_build_api_is_not_evaluated_as_a_project_script() -> Result<(), Box<dyn Error>> {
    let api = ysa_sema::StdRoot::locate()
        .module_file(&ysa_sema::standard_library_module_path("build.ysa"))
        .ok_or("standard build API has no file")?;
    assert!(crate::project::resolve_project_if_present(Path::new(&api))?.is_none());
    Ok(())
}

#[test]
fn known_indirect_assertion_effects_follow_import_edits() {
    let main = "lib :: @import(\"./lib.ysa\")\ninvoke :: proc(callback: proc() bool) bool { return callback() }\nmain :: proc() void {\n    table :: lib.select()\n    callback :: table[1]\n    @assert(invoke(callback))\n}";
    let mut db = Database::new();
    let root = db.insert_source("src/main.ysa", main);
    let helper = db.insert_source(
        "src/lib.ysa",
        "pure :: proc() bool { return true }\npub select :: proc() [2]proc() bool { return [pure, pure] }",
    );
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    assert!(
        db.full_diagnostics(root).is_empty(),
        "{:?}",
        db.full_diagnostics(root)
    );

    db.update_source(helper, "native :: @extern(.c, \"native\", proc() bool, .non_recursive)\nchanged :: proc() bool { return native() }\npure :: proc() bool { return true }\npub select :: proc() [2]proc() bool { return [pure, changed] }");
    let diagnostics = db.full_diagnostics(root);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].source_path.as_deref(), Some("src/main.ysa"));
    let span = diagnostics[0].span.required();
    assert_eq!(&main[span.start..span.end], "invoke(callback)");
    assert!(
        diagnostics[0]
            .message
            .contains("native call with unknown effects")
    );
    assert!(diagnostics[0].message.contains("changed"));

    db.update_source(helper, "recursive :: proc() bool { return recursive() }\npure :: proc() bool { return true }\npub select :: proc() [2]proc() bool { return [pure, recursive] }");
    let diagnostics = db.check_diagnostics(root);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0].message.contains("recursion"),
        "{diagnostics:?}"
    );
    assert_eq!(diagnostics[0].source_path.as_deref(), Some("src/lib.ysa"));
}

#[test]
fn recursion_checks_include_native_callback_targets() {
    let mut db = Database::new();
    let text = r#"
        native :: @extern(.c, "native", proc(entry: proc() void) void, .non_recursive, @callbackBorrowed("entry"))
        callback :: proc() void { native(callback) }
        main :: proc() void { native(callback) }
    "#;
    let root = db.insert_source("main.ysa", text);
    db.set_build_checks(
        root,
        BuildChecks {
            forbid_recursion: true,
            ..BuildChecks::default()
        },
    );
    let diagnostics = db.check_diagnostics(root);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(
        diagnostics[0].message.contains("recursive cycle"),
        "{diagnostics:?}"
    );
    let span = diagnostics[0].span.required();
    assert_eq!(&text[span.start..span.end], "native(callback)");
    assert_eq!(diagnostics[0].source_path.as_deref(), Some("main.ysa"));
}
