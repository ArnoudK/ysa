//! Exercises project initialization, library builds, and build diagnostics through the CLI.

use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

fn temp_project(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let path = std::env::temp_dir().join(format!("ysa-{name}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&path)?;
    Ok(path)
}

fn ysa(directory: &Path, args: &[&str]) -> Result<Output, Box<dyn Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_ysa"))
        .current_dir(directory)
        .args(args)
        .output()?)
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn build_checks_apply_to_commands_profiles_targets_and_cached_objects() -> Result<(), Box<dyn Error>>
{
    let directory = temp_project("build-checks")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::create_dir_all(directory.join("tests"))?;
    let script = "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    graph.checks.forbid_recursion = true\n    graph.checks.require_fixed_width_integers = true\n    graph.checks.max_line_width = Some(80)\n    graph.checks.max_function_body_length = Some(12)\n    graph.checks.max_nesting = Some(1)\n    return graph\n}";
    let body = format!(
        "    value : usize = 0\n    while false {{ while false {{}} }}\n; {}\n{}    visit()\n",
        "x".repeat(80),
        "; comment\n".repeat(10)
    );
    for (path, entry, exit) in [
        ("src/main.ysa", "main :: proc() i32", "return 0"),
        ("tests/violations.ysa", "test \"violations\"", ""),
    ] {
        fs::write(
            directory.join(path),
            format!("visit :: proc() void {{ visit() }}\n{entry} {{\n{body}{exit}\n}}"),
        )?;
    }
    // Warm the native cache before enabling both semantic and source checks.
    fs::write(
        directory.join("build.ysa"),
        script
            .replace("true", "false")
            .replace("Some(80)", "None")
            .replace("Some(12)", "None")
            .replace("Some(1)", "None"),
    )?;
    assert_success(&ysa(&directory, &["build"])?);
    fs::write(directory.join("build.ysa"), script)?;
    for args in [
        &["check"][..],
        &["check", "src/main.ysa"],
        &["build"],
        &["run"],
        &["build", "--release"],
        &["test"],
        &["build", "--target", "aarch64-linux"],
        &["build", "--target", "x86_64-windows"],
    ] {
        let output = ysa(&directory, args)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{args:?}: {stderr}");
        for check in [
            "forbid_recursion",
            "max_line_width",
            "max_function_body_length",
            "max_nesting",
            "require_fixed_width_integers",
        ] {
            assert!(
                stderr.contains(&format!("checks.{check}")),
                "{args:?}: missing {check}: {stderr}"
            );
        }
        let file = if args == ["test"] {
            "violations.ysa"
        } else {
            "main.ysa"
        };
        assert!(stderr.contains(&format!("{file}:3:")), "{args:?}: {stderr}");
        assert!(
            stderr.contains(&format!("{file}:5:81")),
            "{args:?}: {stderr}"
        );
    }
    fs::write(
        directory.join("src/main.ysa"),
        concat!(
            "invoke :: proc(callbacks: [2]proc(value: i32) i32) i32 {\n",
            "    selected :: callbacks[1]\n    return selected(0)\n}\n",
            "identity :: proc(value: i32) i32 { return value }\n",
            "main :: proc() i32 { return invoke([identity, identity]) }\n",
        ),
    )?;
    assert_success(&ysa(&directory, &["run"])?);
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn initialized_project_checks_and_runs() -> Result<(), Box<dyn Error>> {
    let directory = temp_project("init-workflow")?;
    assert_success(&ysa(&directory, &["init", "app"])?);
    let project = directory.join("app");
    let nested = project.join("src/nested");
    fs::create_dir_all(&nested)?;
    for args in [&["check", "."][..], &["build", ".."], &["run"]] {
        assert_success(&ysa(&nested, args)?);
    }
    fs::write(
        project.join("src/main.ysa"),
        "main :: proc() i32 { return 0 }\ntest \"unused\" {\n    value :: 1\n    value :: 2\n}",
    )?;
    let output = ysa(&project, &["check"])?;
    let errors = String::from_utf8(output.stderr)?;
    assert!(
        !output.status.success()
            && errors.contains("`value` shadows")
            && errors.contains("main.ysa:4:"),
        "{errors}"
    );
    // A build leaves test bodies out; `check` type-checks them.
    fs::write(
        project.join("src/main.ysa"),
        "main :: proc() i32 { return 0 }\ntest \"typed\" {\n    flag : bool = 5\n    @assert(flag)\n}",
    )?;
    assert_success(&ysa(&project, &["build"])?);
    let output = ysa(&project, &["check"])?;
    let errors = String::from_utf8(output.stderr)?;
    assert!(
        !output.status.success()
            && errors.contains("main.ysa:3:19: error: Binding `flag` expects `bool`"),
        "{errors}"
    );
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn project_commands_render_build_script_diagnostics() -> Result<(), Box<dyn Error>> {
    let directory = temp_project("diagnostic-workflow")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::write(
        directory.join("src/main.ysa"),
        "main :: proc() i32 { return 0 }",
    )?;
    fs::write(
        directory.join("build.ysa"),
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    graph.defaults.profile = \"debug\"\n    return graph\n}",
    )?;
    for args in [
        vec!["check"],
        vec!["build"],
        vec!["run"],
        vec!["test"],
        vec!["fmt"],
        vec!["build", "src/main.ysa"],
        vec!["check", "src/main.ysa"],
    ] {
        let output = ysa(&directory, &args)?;
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let errors = String::from_utf8(output.stderr)?;
        assert!(
            errors.contains("unknown Defaults.profile `debug`"),
            "{args:?}: {errors}"
        );
        assert!(errors.contains("build.ysa:2:"), "{args:?}: {errors}");
    }
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn check_of_source_file_renders_build_script_type_errors() -> Result<(), Box<dyn Error>> {
    let directory = temp_project("build-script-type-error")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::write(directory.join("src/main.ysa"), "main :: proc() void {}\n")?;
    fs::write(
        directory.join("build.ysa"),
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph {\n    graph : mut std.build.Graph = std.build.graph(\"app\", config)\n    broken : i32 = \"not an integer\"\n    return graph\n}\n",
    )?;
    for args in [
        vec!["check", "src/main.ysa"],
        vec!["dump-mir", "src/main.ysa"],
    ] {
        let output = ysa(&directory, &args)?;
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let errors = String::from_utf8(output.stderr)?;
        assert!(
            errors.contains("build.ysa:4:20: error: Binding `broken` expects `i32`"),
            "{args:?}: {errors}"
        );
        assert!(
            errors.contains("broken : i32 = \"not an integer\""),
            "{args:?}: {errors}"
        );
        assert!(
            !errors.contains("compiler diagnostic(s)"),
            "{args:?}: {errors}"
        );
    }
    fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn library_only_project_has_no_implicit_executable() -> Result<(), Box<dyn Error>> {
    let directory = temp_project("library-workflow")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::write(
        directory.join("build.ysa"),
        r#"std :: @import("std")
Failure :: error { unavailable }
plan :: comptime proc(config: std.build.Config) Failure!std.build.Graph {
    for 0..<1 |attempt| { return Failure.unavailable }
    return std.build.graph("math", config)
}
build :: comptime proc(config: std.build.Config) std.build.Graph {
    graph : mut std.build.Graph = plan(config) catch |_| { give std.build.graph("math", config) }
    limit : u32 = 0
    while limit < 2 { limit = limit + 1 }
    graph.checks.max_nesting = Some(limit)
    defer { graph.executables = [std.build.executable("unexpected", "missing.ysa")] }
    for 0..<1 |pass| {
        graph.executables = []
        graph.library = Some(std.build.library("lib.ysa", ""))
    }
    return graph
}"#,
    )?;
    fs::write(
        directory.join("src/lib.ysa"),
        "pub answer :: proc() i32 { return 42 }",
    )?;
    let output = ysa(&directory, &["run"])?;
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8(output.stderr)?.contains("has no executable targets"));
    assert_success(&ysa(&directory, &["build", "--emit", "static"])?);
    fs::remove_dir_all(directory)?;
    Ok(())
}
