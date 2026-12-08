use super::helpers::*;

fn write_graph(directory: &std::path::Path, body: &str) {
    fs::write(directory.join("build.ysa"), format!(
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {{\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    {body}\n    return graph\n}}\n"
    )).required();
}

fn assert_build_error(directory: &std::path::Path, expected: &str) {
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(directory) else {
        panic!("expected build diagnostic: {expected}");
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.diagnostic.message.contains(expected)
                && d.diagnostic.span.is_some()
                && d.diagnostic.source_path.as_deref() == directory.join("build.ysa").to_str()),
        "expected {expected}: {diagnostics:?}"
    );
}

#[test]
fn build_script_constructs_targets_and_options() {
    let directory = unique_temp_dir("ysa-build-options").required();
    fs::create_dir_all(directory.join("math")).required();
    for (body, names, library) in [
        ("", vec!["app"], false),
        ("graph.executables = []", vec![], false),
        (
            "graph.executables = []\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))",
            vec![],
            true,
        ),
        (
            "graph.executables = [std.build.executable(\"cli\", \"cli.ysa\")]\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))",
            vec!["cli"],
            true,
        ),
    ] {
        write_graph(&directory, body);
        let project = resolve_project(&directory).required();
        assert_eq!(
            project
                .executables
                .iter()
                .map(|target| target.name.as_str())
                .collect::<Vec<_>>(),
            names
        );
        assert_eq!(project.library.is_some(), library);
    }
    write_graph(
        &directory.join("math"),
        "graph.executables = []\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))",
    );
    write_graph(
        &directory,
        r#"
        graph.dependencies = [std.build.pathDependency("math", "math")]
        options : mut std.build.TargetOptions = std.build.targetOptions(std.build.Target.aarch64_linux)
        options.runner = ["qemu-aarch64", "-L", "/sysroot"]
        options.llvm.cpu = "cortex-a72"
        options.llvm.code_model = "small"
        match config.profile { "dev" => { graph.defaults.profile = "release" } _ => {} }
        graph.targets = [std.build.targetOptions(std.build.Target.x86_64_linux), options]
    "#,
    );
    let project = resolve_project(&directory).required();
    assert_eq!(
        project.dependencies.get("math").required().library_path,
        directory.join("math/src/lib.ysa")
    );
    let linux = project.build.targets.get("x86_64-linux").required();
    assert_eq!(linux.runtime.runner, None);
    assert_eq!(linux.link.dynamic_linker, None);
    assert_eq!(
        merge_llvm_options(Some(linux), &NativeLlvmOptions::default()).required(),
        NativeLlvmOptions::default()
    );
    let arm = project.build.targets.get("aarch64-linux").required();
    let llvm = merge_llvm_options(Some(arm), &NativeLlvmOptions::default()).required();
    assert_eq!(llvm.cpu.as_deref(), Some("cortex-a72"));
    assert_eq!(llvm.code_model, Some(LlvmCodeModel::Small));
    assert_eq!(
        arm.runtime.runner.as_ref().required(),
        &["qemu-aarch64", "-L", "/sysroot"]
    );
    let defaults =
        build_defaults_for_input(&BuildInput::resolve(directory.to_str().required()).required())
            .required();
    assert_eq!(defaults.profile, BuildProfile::Release);
    assert_eq!(defaults.target, host_target().required());
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_rejects_invalid_configuration_before_target_selection() {
    let directory = unique_temp_dir("ysa-build-invalid-options").required();
    fs::create_dir_all(&directory).required();
    for (body, expected) in [
        (
            r#"graph.defaults.profile = "debug""#,
            "unknown Defaults.profile",
        ),
        (
            r#"graph.defaults.backend = "other""#,
            "unknown Defaults.backend",
        ),
        (
            r#"options : mut std.build.TargetOptions = std.build.targetOptions(config.target)
    options.llvm.code_model = "typo"
    graph.targets = [options]"#,
            "unknown llvm.code_model",
        ),
        (
            r#"options : mut std.build.TargetOptions = std.build.targetOptions(config.target)
    options.runner = [""]
    graph.targets = [options]"#,
            "runner command must not be empty",
        ),
        (
            r#"graph.executables = [std.build.executable("cli", "")]"#,
            "non-empty `path`",
        ),
        (
            r#"graph.library = Some(std.build.library("", ""))"#,
            "non-empty `path`",
        ),
        (
            r#"graph.executables = [std.build.executable("cli", "one.ysa"), std.build.executable("cli", "two.ysa")]"#,
            "duplicate executable target",
        ),
        (
            r#"graph.dependencies = [std.build.pathDependency("math", "missing"), std.build.pathDependency("math", "missing")]"#,
            "duplicate dependency alias",
        ),
        (
            "graph.targets = [std.build.targetOptions(config.target), std.build.targetOptions(config.target)]",
            "duplicate target",
        ),
    ] {
        write_graph(&directory, body);
        assert_build_error(&directory, expected);
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_assertion_reports_its_entry_without_a_synthetic_caller() {
    let directory = unique_temp_dir("ysa-build-assertion").required();
    fs::create_dir_all(&directory).required();
    write_graph(&directory, "@assert(graph.checks.forbid_recursion)");
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("expected build assertion failure");
    };
    let Some(assertion) = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.diagnostic.message.contains("assertion failed"))
    else {
        panic!("expected assertion report: {diagnostics:?}");
    };
    let path = directory.join("build.ysa");
    assert_eq!(assertion.diagnostic.source_path.as_deref(), path.to_str());
    assert!(
        assertion
            .diagnostic
            .message
            .contains("graph.checks.forbid_recursion = false"),
        "{assertion:?}"
    );
    let (_, trace) = assertion
        .diagnostic
        .message
        .split_once("  stack:\n")
        .required();
    assert_eq!(trace.lines().count(), 1, "{trace}");
    assert!(
        trace
            .trim_end()
            .ends_with(&format!(" at {}:4:5", path.display())),
        "{trace}"
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_scripts_use_normal_type_errors_before_interpretation() {
    let directory = unique_temp_dir("ysa-build-typing").required();
    fs::create_dir_all(&directory).required();
    for (body, expected) in [
        ("graph.checks = std.build.Checks.{}", "missing"),
        ("graph.name = 1", "string"),
        ("graph.targets = [true]", "TargetOptions"),
        ("graph.defaults.default_target = 1", "Target"),
        (
            "graph.library = std.build.library(\"lib.ysa\", \"\")",
            "Library",
        ),
        ("graph.checks.max_line_width = Some(true)", "u32"),
        ("graph.checks.max_line_width = Some(4294967296)", "u32"),
        ("graph.checks.max_line_width = 80", "?u32"),
        (
            "match false { true => { graph.name = 1 } false => {} }",
            "string",
        ),
        ("graph.runer = []", "runer"),
        (
            "fixed :: std.build.graph(\"fixed\", config)\n    fixed.name = \"changed\"",
            "nonmut",
        ),
    ] {
        write_graph(&directory, body);
        assert_build_error(&directory, expected);
    }
    fs::write(
        directory.join("helper.ysa"),
        "pub name :: comptime proc() string { return 1 }",
    )
    .required();
    fs::write(directory.join("build.ysa"), "std :: @import(\"std\") helper :: @import(\"./helper.ysa\") build :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.graph(helper.name(), config) }").required();
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("expected imported type error")
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.diagnostic.message.contains("string")
                && d.diagnostic.span.is_some()
                && d.diagnostic.source_path.as_deref() == directory.join("helper.ysa").to_str()),
        "{diagnostics:?}"
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_checks_entry_signature_and_duplicates() {
    let directory = unique_temp_dir("ysa-build-entry").required();
    fs::create_dir_all(&directory).required();
    let script = directory.join("build.ysa");
    let entry = "pub build :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.graph(\"app\", config) }";
    fs::write(&script, format!("std :: @import(\"std\")\n{entry}")).required();
    assert_eq!(resolve_project(&directory).required().package_name, "app");
    fs::write(
        &script,
        format!("std :: @import(\"std\")\n{entry}\n{entry}"),
    )
    .required();
    assert_build_error(&directory, "`build` shadows");
    for entry in [
        "build :: comptime proc(config: i32) std.build.Graph { return std.build.graph(\"app\", std.build.Config.{target: std.build.Target.x86_64_linux, profile: \"dev\"}) }",
        "Graph :: struct {} build :: comptime proc(config: std.build.Config) Graph { return Graph.{} }",
    ] {
        fs::write(&script, format!("std :: @import(\"std\")\n{entry}")).required();
        assert_build_error(
            &directory,
            "must take `std.build.Config` and return `std.build.Graph`",
        );
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_checks_validate_ranges_and_constructor_defaults() {
    let directory = unique_temp_dir("ysa-build-source-limits").required();
    fs::create_dir_all(&directory).required();
    write_graph(&directory, "");
    assert_eq!(
        resolve_project(&directory).required().build.checks,
        ysa_db::BuildChecks::default()
    );
    for (body, nesting) in [(5, 0), (u32::MAX, u32::MAX)] {
        write_graph(
            &directory,
            &format!(
                "graph.checks = std.build.Checks.{{forbid_recursion: true, no_external_dependencies: true, require_fixed_width_integers: true, max_line_width: Some(4294967295), max_function_body_length: Some({body}), max_nesting: Some({nesting})}}"
            ),
        );
        assert_eq!(
            resolve_project(&directory).required().build.checks,
            ysa_db::BuildChecks {
                forbid_recursion: true,
                no_external_dependencies: true,
                require_fixed_width_integers: true,
                max_line_width: Some(u32::MAX),
                max_function_body_length: Some(body),
                max_nesting: Some(nesting),
            }
        );
    }
    for name in ["max_line_width", "max_function_body_length"] {
        write_graph(&directory, &format!("graph.checks.{name} = Some(0)"));
        assert_build_error(&directory, "1..4294967295");
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn git_policy_rejects_direct_and_transitive_git_before_checkout_and_allows_paths() {
    let directory = unique_temp_dir("ysa-build-git-policy").required();
    fs::create_dir_all(directory.join("local")).required();
    let forbidden = "graph.dependencies = [std.build.gitDependency(\"remote\", \"invalid-url\", \"invalid-revision\")]";
    write_graph(
        &directory,
        &format!("graph.checks.no_external_dependencies = true\n    {forbidden}"),
    );
    assert_build_error(&directory, "checks.no_external_dependencies");
    write_graph(
        &directory.join("local"),
        "graph.executables = []\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))",
    );
    write_graph(
        &directory,
        "graph.checks.no_external_dependencies = true\n    graph.dependencies = [std.build.pathDependency(\"local\", \"local\")]",
    );
    assert_eq!(resolve_project(&directory).required().dependencies.len(), 1);
    write_graph(
        &directory.join("local"),
        &format!(
            "graph.executables = []\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))\n    {forbidden}"
        ),
    );
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("expected inherited Git restriction")
    };
    assert!(
        diagnostics.iter().any(|d| d
            .diagnostic
            .message
            .contains("Git dependency `remote` is forbidden")
            && d.diagnostic.source_path.as_deref() == directory.join("local/build.ysa").to_str()
            && d.diagnostic.span.is_some()),
        "{diagnostics:?}"
    );
    assert!(!directory.join(".ysa/dependencies").exists());
    fs::remove_dir_all(directory).required();
}

#[test]
fn source_limits_govern_build_scripts_and_imports_even_with_type_errors() {
    let directory = unique_temp_dir("ysa-build-limit-enforcement").required();
    fs::create_dir_all(directory.join("src")).required();
    write_graph(
        &directory,
        "value : usize = 0\n    graph.checks.require_fixed_width_integers = true\n    graph.checks.max_function_body_length = Some(1)\n    graph.checks.max_nesting = Some(0)\n    match true { _ => {} }",
    );
    for expected in [
        "checks.require_fixed_width_integers",
        "body of `build` has 9 lines",
        "checks.max_nesting: `match` body has nesting depth 1; maximum is 0",
    ] {
        assert_build_error(&directory, expected);
    }
    write_graph(
        &directory,
        "graph.checks.max_function_body_length = Some(5)",
    );
    fs::write(
        directory.join("src/main.ysa"),
        "helper :: @import(\"./helper.ysa\")\nmain :: proc() Missing { return 0 }",
    )
    .required();
    fs::write(
        directory.join("src/helper.ysa"),
        "pub unused :: proc() void {\n; comment\n\n\n\n}",
    )
    .required();
    let output = crate::compile_path(directory.join("src/main.ysa").to_string_lossy()).required();
    assert!(
        output
            .diagnostics
            .iter()
            .any(|d| d.message.contains("max_function_body_length")
                && d.source_path.as_deref() == directory.join("src/helper.ysa").to_str()),
        "{:?}",
        output.diagnostics
    );
    assert!(
        output
            .diagnostics
            .iter()
            .any(|d| d.message.contains("Missing"))
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn compilation_applies_dependency_source_limits_without_inheriting_parent_limits() {
    let directory = unique_temp_dir("ysa-dependency-source-limits").required();
    let dependency = directory.join("local");
    fs::create_dir_all(directory.join("src")).required();
    fs::create_dir_all(dependency.join("src")).required();
    let library =
        "graph.executables = []\n    graph.library = Some(std.build.library(\"lib.ysa\", \"\"))";
    let imports = "graph.dependencies = [std.build.pathDependency(\"dep\", \"local\")]";
    write_graph(
        &dependency,
        &format!("{library}\n    graph.checks.max_function_body_length = Some(7)"),
    );
    write_graph(&directory, imports);
    fs::write(
        directory.join("src/main.ysa"),
        "dep :: @import(\"dep\")\nmain :: proc() void { dep.work() }",
    )
    .required();
    fs::write(
        dependency.join("src/lib.ysa"),
        "pub work :: proc() void {\n; comment\n\n\n\n\n\n\n}",
    )
    .required();
    let main = directory
        .join("src/main.ysa")
        .to_string_lossy()
        .into_owned();
    let output = crate::compile_path(&main).required();
    assert_eq!(output.diagnostics.len(), 1, "{:?}", output.diagnostics);
    assert_eq!(
        output.diagnostics[0].source_path.as_deref(),
        dependency.join("src/lib.ysa").to_str()
    );
    assert!(
        output.diagnostics[0]
            .message
            .contains("max_function_body_length")
    );
    write_graph(&dependency, library);
    write_graph(
        &directory,
        &format!("{imports}\n    graph.checks.max_function_body_length = Some(7)"),
    );
    let output = crate::compile_path(main).required();
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    fs::remove_dir_all(directory).required();
}

#[test]
fn compile_path_reports_build_script_type_errors_with_locations() {
    let directory = unique_temp_dir("ysa-build-script-type-error").required();
    fs::create_dir_all(directory.join("src")).required();
    let script = directory.join("build.ysa");
    fs::write(
        &script,
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    broken : i32 = \"not an integer\"\n    return graph\n}\n",
    )
    .required();
    fs::write(directory.join("src/main.ysa"), "main :: proc() void {}\n").required();
    let Err(NativeBuildError::Diagnostics(diagnostics)) =
        compile_path(directory.join("src/main.ysa").to_string_lossy())
    else {
        panic!("expected build-script diagnostics from compile_path");
    };
    let script_path = script.to_string_lossy();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.diagnostic.source_path.as_deref() == Some(script_path.as_ref())
                && diagnostic.render().starts_with(&format!(
                    "{script_path}:4:20: error: Binding `broken` expects `i32`"
                ))
        }),
        "{diagnostics:?}"
    );
    fs::remove_dir_all(directory).required();
}
