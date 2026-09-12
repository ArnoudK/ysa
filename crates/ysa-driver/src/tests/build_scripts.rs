use super::helpers::*;

fn write_graph(directory: &std::path::Path, fields: &str) {
    fs::write(
        directory.join("build.ysa"),
        format!(
            "std :: @import(\"std\")\n\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {{\n    return std.build.Graph.{{name: \"app\", {fields}}}\n}}\n"
        ),
    )
    .required();
}

#[test]
fn build_script_distinguishes_omitted_empty_and_library_targets() {
    let directory = unique_temp_dir("ysa-build-target-defaults").required();
    fs::create_dir_all(&directory).required();
    for (fields, names, has_library) in [
        ("", vec!["app"], false),
        ("executables: []", vec![], false),
        (
            "library: Some(std.build.Library.{path: \"lib.ysa\"})",
            vec![],
            true,
        ),
        (
            "library: Some(std.build.Library.{path: \"lib.ysa\"}), executables: []",
            vec![],
            true,
        ),
        (
            "library: Some(std.build.Library.{path: \"lib.ysa\"}), executables: [std.build.executable(\"cli\", \"cli.ysa\")]",
            vec!["cli"],
            true,
        ),
    ] {
        write_graph(&directory, fields);
        let project = resolve_project(&directory).required();
        assert_eq!(
            project
                .executables
                .iter()
                .map(|target| target.name.as_str())
                .collect::<Vec<_>>(),
            names,
            "{fields}"
        );
        assert_eq!(project.library.is_some(), has_library, "{fields}");
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_named_options_keep_unspecified_defaults() {
    let directory = unique_temp_dir("ysa-build-named-options").required();
    fs::create_dir_all(&directory).required();
    write_graph(
        &directory,
        r#"
        defaults: std.build.Defaults.{profile: "release"},
        targets: [
            std.build.TargetOptions.{target: std.build.Target.x86_64_linux},
            std.build.TargetOptions.{
                target: std.build.Target.aarch64_linux,
                runner: ["qemu-aarch64", "-L", "/sysroot"],
                llvm: std.build.LlvmOptions.{cpu: "cortex-a72", code_model: "small"},
            },
        ],
    "#,
    );
    let project = resolve_project(&directory).required();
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
    let defaults = build_defaults_for_input(directory.to_str().required()).required();
    assert_eq!(defaults.profile, BuildProfile::Release);
    assert_eq!(defaults.target, host_target().required());
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_named_path_dependency_omits_git_fields() {
    let directory = unique_temp_dir("ysa-build-named-dependency").required();
    let dependency = directory.join("math");
    fs::create_dir_all(&dependency).required();
    write_graph(
        &dependency,
        "library: Some(std.build.Library.{path: \"lib.ysa\"})",
    );
    write_graph(
        &directory,
        r#"dependencies: [std.build.Dependency.{alias: "math", path: "math"}]"#,
    );
    let project = resolve_project(&directory).required();
    assert_eq!(
        project.dependencies.get("math").required().library_path,
        dependency.join("src/lib.ysa")
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_rejects_invalid_configuration_before_target_selection() {
    let directory = unique_temp_dir("ysa-build-invalid-options").required();
    fs::create_dir_all(&directory).required();
    let script = directory.join("build.ysa");
    for (fields, expected) in [
        (
            r#"defaults: std.build.Defaults.{profile: "debug"}"#,
            "unknown Defaults.profile",
        ),
        (
            r#"defaults: std.build.Defaults.{backend: "other"}"#,
            "unknown Defaults.backend",
        ),
        (
            "defaults: std.build.Defaults.{default_target: 1}",
            "must be a `Target` enum member",
        ),
        (
            r#"targets: [std.build.TargetOptions.{target: "aarch64-linux"}]"#,
            "must be a `Target` enum member",
        ),
        (
            r#"targets: [std.build.TargetOptions.{target: std.build.Target.aarch64_linux, llvm: std.build.LlvmOptions.{code_model: "typo"}}]"#,
            "unknown llvm.code_model",
        ),
        (
            r#"targets: [std.build.TargetOptions.{target: std.build.Target.aarch64_linux, runner: [""]}]"#,
            "runner command must not be empty",
        ),
        (
            r#"executables: [std.build.Executable.{name: "cli", path: ""}]"#,
            "non-empty `path`",
        ),
        (
            r#"executables: [std.build.Executable.{path: "main.ysa"}]"#,
            "non-empty `name`",
        ),
        (
            r#"library: Some(std.build.Library.{path: ""})"#,
            "non-empty `path`",
        ),
        (
            r#"executables: [std.build.executable("cli", "one.ysa"), std.build.executable("cli", "two.ysa")]"#,
            "duplicate executable target",
        ),
        (
            r#"dependencies: [std.build.pathDependency("math", "missing"), std.build.pathDependency("math", "missing")]"#,
            "duplicate dependency alias",
        ),
        (
            r#"targets: [std.build.TargetOptions.{target: std.build.Target.x86_64_linux, runer: ["qemu"]}]"#,
            "unknown `TargetOptions` field `runer`",
        ),
    ] {
        write_graph(&directory, fields);
        let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
            panic!("expected a located diagnostic for {fields}");
        };
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains(expected)
                    && diagnostic.span.is_some()
                    && diagnostic.source_path.as_deref() == script.to_str()
            }),
            "{expected}: {diagnostics:?}"
        );
    }
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_script_accepts_public_entry_and_rejects_duplicates() {
    let directory = unique_temp_dir("ysa-build-public-entry").required();
    fs::create_dir_all(&directory).required();
    let script = directory.join("build.ysa");
    let entry = "pub build :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.Graph.{name: \"app\"} }";
    fs::write(&script, format!("std :: @import(\"std\")\n{entry}")).required();
    assert_eq!(resolve_project(&directory).required().package_name, "app");
    fs::write(
        &script,
        format!("std :: @import(\"std\")\n{entry}\n{entry}"),
    )
    .required();
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("expected a duplicate build diagnostic");
    };
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("duplicate `build`"))
    );
    fs::remove_dir_all(directory).required();
}

#[test]
fn build_source_limits_validate_types_ranges_and_defaults() {
    let directory = unique_temp_dir("ysa-build-source-limits").required();
    fs::create_dir_all(&directory).required();
    write_graph(&directory, "");
    assert_eq!(
        resolve_project(&directory).required().build.checks,
        ysa_db::BuildChecks::default()
    );
    write_graph(
        &directory,
        "checks: std.build.Checks.{no_external_dependencies: true, max_line_width: Some(4294967295), max_function_body_length: Some(100)}",
    );
    let checks = resolve_project(&directory).required().build.checks;
    assert!(checks.no_external_dependencies);
    assert_eq!(checks.max_line_width, Some(u32::MAX));
    assert_eq!(checks.max_function_body_length, Some(100));
    write_graph(
        &directory,
        "checks: std.build.Checks.{max_line_width: None, max_function_body_length: None}",
    );
    assert_eq!(
        resolve_project(&directory).required().build.checks,
        ysa_db::BuildChecks::default()
    );
    for name in ["max_line_width", "max_function_body_length"] {
        for value in [
            "Some(0)",
            "Some(-1)",
            "Some(4294967296)",
            "Some(true)",
            "Some(1.5)",
            "Some(None)",
            "80",
            "false",
        ] {
            write_graph(
                &directory,
                &format!("checks: std.build.Checks.{{{name}: {value}}}"),
            );
            let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory)
            else {
                panic!("expected a located diagnostic for {name}: {value}");
            };
            assert!(
                diagnostics.iter().any(|d| (d.message.contains(name)
                    || (value == "Some(1.5)"
                        && d.message.contains("could not evaluate comptime proc")))
                    && d.span.is_some()
                    && d.source_path.as_deref() == directory.join("build.ysa").to_str()),
                "{name}: {value}: {diagnostics:?}"
            );
        }
    }
    write_graph(
        &directory,
        "checks: std.build.Checks.{no_external_dependencies: 1}",
    );
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("expected a boolean validation error");
    };
    assert!(diagnostics.iter().any(|d| {
        d.message
            .contains("no_external_dependencies must be a bool")
    }));
    fs::remove_dir_all(directory).required();
}

#[test]
fn git_policy_rejects_direct_and_transitive_git_before_checkout_and_allows_paths() {
    let directory = unique_temp_dir("ysa-build-git-policy").required();
    fs::create_dir_all(directory.join("local")).required();
    let forbidden = "dependencies: [std.build.gitDependency(\"remote\", \"invalid-url\", \"invalid-revision\")]";
    write_graph(
        &directory,
        &format!("checks: std.build.Checks.{{no_external_dependencies: true}}, {forbidden}"),
    );
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("expected a Git policy error before dependency resolution");
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("checks.no_external_dependencies")
                && d.source_path.as_deref() == directory.join("build.ysa").to_str()),
        "{diagnostics:?}"
    );
    write_graph(
        &directory.join("local"),
        "library: Some(std.build.Library.{path: \"lib.ysa\"})",
    );
    write_graph(
        &directory,
        "checks: std.build.Checks.{no_external_dependencies: true}, dependencies: [std.build.pathDependency(\"local\", \"local\")]",
    );
    assert_eq!(resolve_project(&directory).required().dependencies.len(), 1);
    write_graph(
        &directory.join("local"),
        &format!(
            "library: Some(std.build.Library.{{path: \"lib.ysa\"}}), checks: std.build.Checks.{{no_external_dependencies: false}}, {forbidden}"
        ),
    );
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("a path package must not bypass an inherited Git restriction");
    };
    assert!(
        diagnostics.iter().any(
            |d| d.message.contains("Git dependency `remote` is forbidden")
                && d.source_path.as_deref() == directory.join("local/build.ysa").to_str()
                && d.span.is_some()
        ),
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
        "checks: std.build.Checks.{max_function_body_length: Some(1)}",
    );
    let Err(NativeBuildError::Diagnostics(diagnostics)) = resolve_project(&directory) else {
        panic!("the build body exceeds one line");
    };
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("body of `build` has 3 lines")),
        "{diagnostics:?}"
    );
    write_graph(
        &directory,
        "checks: std.build.Checks.{max_function_body_length: Some(3)}",
    );
    fs::write(
        directory.join("src/main.ysa"),
        "helper :: @import(\"./helper.ysa\")\nmain :: proc() Missing { return 0 }",
    )
    .required();
    fs::write(
        directory.join("src/helper.ysa"),
        "pub unused :: proc() void {\n; comment\n\n}",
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
    write_graph(
        &dependency,
        "library: Some(std.build.Library.{path: \"lib.ysa\"}), checks: std.build.Checks.{max_function_body_length: Some(3)}",
    );
    write_graph(
        &directory,
        "dependencies: [std.build.pathDependency(\"dep\", \"local\")]",
    );
    fs::write(
        directory.join("src/main.ysa"),
        "dep :: @import(\"dep\")\nmain :: proc() void { dep.work() }",
    )
    .required();
    let body = "pub work :: proc() void {\n; comment\n\n}";
    fs::write(dependency.join("src/lib.ysa"), body).required();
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
    write_graph(
        &dependency,
        "library: Some(std.build.Library.{path: \"lib.ysa\"})",
    );
    write_graph(
        &directory,
        "dependencies: [std.build.pathDependency(\"dep\", \"local\")], checks: std.build.Checks.{max_function_body_length: Some(3)}",
    );
    let output = crate::compile_path(main).required();
    assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
    fs::remove_dir_all(directory).required();
}
