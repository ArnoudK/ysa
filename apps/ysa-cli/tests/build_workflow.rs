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
fn build_recursion_policy_applies_to_commands_profiles_and_test_entries()
-> Result<(), Box<dyn Error>> {
    let directory = temp_project("recursion-policy")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::create_dir_all(directory.join("tests"))?;
    let script = "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.Graph.{name: \"app\", checks: std.build.Checks.{forbid_recursion: true}} }";
    fs::write(directory.join("build.ysa"), script)?;
    let recursive = "visit :: proc() i32 { return visit() }\nmain :: proc() i32 { return visit() }";
    fs::write(directory.join("src/main.ysa"), recursive)?;
    fs::write(
        directory.join("tests/recursive.ysa"),
        "visit :: proc() i32 { return visit() }\ntest \"recursive\" { _ = visit() }",
    )?;
    for args in [
        vec!["check"],
        vec!["check", "src/main.ysa"],
        vec!["build"],
        vec!["run"],
        vec!["build", "--release"],
        vec!["test"],
        vec!["build", "--target", "aarch64-linux"],
        vec!["build", "--target", "x86_64-windows"],
    ] {
        let output = ysa(&directory, &args)?;
        assert!(!output.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("checks.forbid_recursion") && stderr.contains("recursive cycle"),
            "{args:?}: {stderr}"
        );
    }
    // An existing object must not bypass a newly enabled check.
    fs::write(directory.join("build.ysa"), script.replace("true", "false"))?;
    assert_success(&ysa(&directory, &["build"])?);
    fs::write(directory.join("build.ysa"), script)?;
    assert!(!ysa(&directory, &["build"])?.status.success());
    fs::write(
        directory.join("src/main.ysa"),
        "main :: proc() i32 { return 0 }",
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
    assert_success(&ysa(&project, &["check"])?);
    assert_success(&ysa(&project, &["run"])?);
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
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.Graph.{defaults: std.build.Defaults.{profile: \"debug\"}} }",
    )?;
    for args in [
        vec!["check"],
        vec!["build"],
        vec!["run"],
        vec!["test"],
        vec!["fmt"],
        vec!["build", "src/main.ysa"],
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
fn library_only_project_has_no_implicit_executable() -> Result<(), Box<dyn Error>> {
    let directory = temp_project("library-workflow")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::write(
        directory.join("build.ysa"),
        "std :: @import(\"std\")\nbuild :: comptime proc(config: std.build.Config) std.build.Graph { return std.build.Graph.{name: \"math\", library: Some(std.build.Library.{path: \"lib.ysa\"})} }",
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

#[test]
fn source_limits_apply_to_cli_commands_and_cached_builds() -> Result<(), Box<dyn Error>> {
    let directory = temp_project("source-limits")?;
    fs::create_dir_all(directory.join("src"))?;
    fs::create_dir_all(directory.join("tests"))?;
    let script = "std :: @import(\"std\")\nbuild :: comptime proc(\n    config: std.build.Config,\n) std.build.Graph {\n    return std.build.Graph.{\n        name: \"app\",\n        checks: std.build.Checks.{\n            max_line_width: Some(80),\n            max_function_body_length: Some(12),\n        },\n    }\n}";
    let main = format!(
        "main :: proc() i32 {{\n{}    return 0\n}}",
        "; comment\n".repeat(11)
    );
    let test = format!("test \"long\" {{\n{}}}", "; comment\n".repeat(12));
    fs::write(directory.join("src/main.ysa"), &main)?;
    fs::write(directory.join("tests/long.ysa"), test)?;
    fs::write(
        directory.join("build.ysa"),
        script.replace("Some(12)", "None"),
    )?;
    assert_success(&ysa(&directory, &["build"])?);
    fs::write(directory.join("build.ysa"), script)?;
    for args in [
        vec!["check"],
        vec!["check", "src/main.ysa"],
        vec!["build"],
        vec!["run"],
        vec!["build", "--release"],
        vec!["test"],
        vec!["build", "--target", "aarch64-linux"],
    ] {
        let output = ysa(&directory, &args)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains("checks.max_function_body_length"),
            "{args:?}: {stderr}"
        );
    }
    fs::write(
        directory.join("src/main.ysa"),
        format!("main :: proc() i32 {{ return 0 }}\n; {}", "x".repeat(80)),
    )?;
    let output = ysa(&directory, &["check"])?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success()
            && stderr.contains("checks.max_line_width")
            && stderr.contains("main.ysa:2:81"),
        "{stderr}"
    );
    fs::write(
        directory.join("src/main.ysa"),
        "main :: proc() i32 { return 0 }",
    )?;
    assert_success(&ysa(&directory, &["run"])?);
    fs::remove_dir_all(directory)?;
    Ok(())
}
