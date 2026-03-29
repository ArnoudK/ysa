use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use ysa_backend_llvm::Target;
use ysa_driver::{
    BuildProfile, NativeBuildOptions, NativeToolchainOptions, build_native_executable,
    compile_path, host_target, parse_target_name,
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("e2e") => run_e2e(args.collect()),
        _ => {
            print_usage();
            Ok(())
        }
    }
}

fn run_e2e(args: Vec<String>) -> Result<(), String> {
    let mut target = None;
    let mut profile = BuildProfile::Dev;
    let mut toolchain = NativeToolchainOptions::default();
    let mut selected = Vec::new();
    let mut list_only = false;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--target" => {
                let Some(value) = iter.next() else {
                    return Err("missing value after `--target`".to_string());
                };
                target = Some(
                    parse_target_name(&value).ok_or_else(|| format!("unknown target `{value}`"))?,
                );
            }
            "--release" => profile = BuildProfile::Release,
            "--sysroot" => {
                let Some(value) = iter.next() else {
                    return Err("missing value after `--sysroot`".to_string());
                };
                toolchain.sysroot = Some(PathBuf::from(value));
            }
            "--runner" => {
                let Some(value) = iter.next() else {
                    return Err("missing value after `--runner`".to_string());
                };
                let mut runner = vec![value];
                while let Some(next) = iter.next() {
                    if next == "--" {
                        break;
                    }
                    runner.push(next);
                }
                toolchain.runner = Some(runner);
            }
            "--list" => list_only = true,
            other => selected.push(other.to_string()),
        }
    }

    let cases = discover_cases(&repo_root().join("e2e").join("cases"))?;
    if list_only {
        for case in &cases {
            println!("{}/{}", case.suite, case.name);
        }
        return Ok(());
    }

    let target = match target {
        Some(target) => target,
        None => {
            host_target().map_err(|error| format!("failed to detect host target: {error:?}"))?
        }
    };

    let cases = if selected.is_empty() {
        cases
    } else {
        let mut filtered = Vec::new();
        for name in selected {
            let Some(case) = cases
                .iter()
                .find(|case| format!("{}/{}", case.suite, case.name) == name)
            else {
                return Err(format!("unknown e2e case `{name}`"));
            };
            filtered.push(case.clone());
        }
        filtered
    };

    if cases.is_empty() {
        return Err("no e2e cases found".to_string());
    }

    for case in &cases {
        run_case(case, target, profile, &toolchain)?;
    }

    println!(
        "e2e: {} case(s) passed for target {}",
        cases.len(),
        format_target(target)
    );
    Ok(())
}

#[derive(Clone, Debug)]
struct E2eCase {
    suite: String,
    name: String,
    source_path: PathBuf,
    expectation: E2eExpectation,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct E2eExpectation {
    #[serde(default)]
    kind: E2eExpectationKind,
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    status: i32,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    messages: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum E2eExpectationKind {
    #[default]
    Run,
    CompileError,
}

fn discover_cases(dir: &Path) -> Result<Vec<E2eCase>, String> {
    let suites = fs::read_dir(dir)
        .map_err(|error| format!("failed to read e2e directory {}: {error}", dir.display()))?;
    let mut cases = Vec::new();

    for suite in suites {
        let suite = suite.map_err(|error| format!("failed to read e2e suite entry: {error}"))?;
        let suite_path = suite.path();
        if !suite_path.is_dir() {
            continue;
        }
        let Some(suite_name) = suite_path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let entries = fs::read_dir(&suite_path).map_err(|error| {
            format!("failed to read e2e suite {}: {error}", suite_path.display())
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("failed to read e2e case entry: {error}"))?;
            let source_path = entry.path();
            if source_path.extension().and_then(|value| value.to_str()) != Some("ysa") {
                continue;
            }
            let Some(case_name) = source_path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            let expectation_path = source_path.with_extension("toml");
            if !expectation_path.exists() {
                return Err(format!(
                    "e2e case `{suite_name}/{case_name}` must have expectation file {}",
                    expectation_path.display()
                ));
            }
            let expectation_source = fs::read_to_string(&expectation_path).map_err(|error| {
                format!(
                    "failed to read expectation {}: {error}",
                    expectation_path.display()
                )
            })?;
            let expectation =
                toml::from_str::<E2eExpectation>(&expectation_source).map_err(|error| {
                    format!(
                        "failed to parse expectation {}: {error}",
                        expectation_path.display()
                    )
                })?;
            cases.push(E2eCase {
                suite: suite_name.to_string(),
                name: case_name.to_string(),
                source_path,
                expectation,
            });
        }
    }

    cases.sort_by(|lhs, rhs| {
        lhs.suite
            .cmp(&rhs.suite)
            .then_with(|| lhs.name.cmp(&rhs.name))
    });
    Ok(cases)
}

fn run_case(
    case: &E2eCase,
    target: Target,
    profile: BuildProfile,
    toolchain: &NativeToolchainOptions,
) -> Result<(), String> {
    match case.expectation.kind {
        E2eExpectationKind::Run => run_execution_case(case, target, profile, toolchain)?,
        E2eExpectationKind::CompileError => run_compile_error_case(case)?,
    }

    println!(
        "pass [{}] {}/{}",
        format_target(target),
        case.suite,
        case.name
    );
    Ok(())
}

fn run_execution_case(
    case: &E2eCase,
    target: Target,
    profile: BuildProfile,
    toolchain: &NativeToolchainOptions,
) -> Result<(), String> {
    let output_path = unique_temp_dir("ysa-e2e")
        .join(case.name.replace('-', "_"))
        .with_extension(target.executable_extension());
    let artifact = build_native_executable(
        case.source_path
            .to_str()
            .ok_or_else(|| format!("non-utf8 path {}", case.source_path.display()))?,
        &NativeBuildOptions {
            target,
            output_path: Some(output_path),
            profile,
            toolchain: toolchain.clone(),
            ..NativeBuildOptions::default()
        },
    )
    .map_err(|error| {
        format!(
            "case `{}/{}` failed to build: {error:?}",
            case.suite, case.name
        )
    })?;

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .args(&case.expectation.args)
        .output()
        .map_err(|error| {
            format!(
                "case `{}/{}` failed to run {}: {error}",
                case.suite, case.name, artifact.execution_plan.program
            )
        })?;

    let status = output.status.code().unwrap_or(1);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if status != case.expectation.status {
        return Err(format!(
            "case `{}/{}` returned status {}, expected {}",
            case.suite, case.name, status, case.expectation.status
        ));
    }
    if stdout != case.expectation.stdout {
        return Err(format!(
            "case `{}/{}` produced unexpected stdout\nexpected: {:?}\nactual:   {:?}",
            case.suite, case.name, case.expectation.stdout, stdout
        ));
    }
    if stderr != case.expectation.stderr {
        return Err(format!(
            "case `{}/{}` produced unexpected stderr\nexpected: {:?}\nactual:   {:?}",
            case.suite, case.name, case.expectation.stderr, stderr
        ));
    }
    Ok(())
}

fn run_compile_error_case(case: &E2eCase) -> Result<(), String> {
    let output = compile_path(
        case.source_path
            .to_str()
            .ok_or_else(|| format!("non-utf8 path {}", case.source_path.display()))?,
    )
    .map_err(|error| {
        format!(
            "case `{}/{}` failed to compile source: {error}",
            case.suite, case.name
        )
    })?;

    if output.diagnostics.is_empty() {
        return Err(format!(
            "case `{}/{}` compiled successfully but expected compile errors",
            case.suite, case.name
        ));
    }

    let rendered = output
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.render(&output.source))
        .collect::<Vec<_>>()
        .join("\n");

    for message in &case.expectation.messages {
        if !rendered.contains(message) {
            return Err(format!(
                "case `{}/{}` did not contain expected diagnostic text\nmissing: {:?}\nactual diagnostics:\n{}",
                case.suite, case.name, message, rendered
            ));
        }
    }

    Ok(())
}

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = env::temp_dir().join(format!("{prefix}-{nanos}-{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn format_target(target: Target) -> &'static str {
    match target {
        Target::LINUX_X86_64 => "x86_64-linux",
        Target::LINUX_AARCH64 => "aarch64-linux",
    }
}

fn print_usage() {
    println!("usage:");
    println!(
        "  cargo run -p xtask -- e2e [--target <x86_64-linux|aarch64-linux>] [--sysroot <path>] [--runner <cmd...>] [--release] [--list] [case...]"
    );
    println!();
    println!("notes:");
    println!(
        "  - cross-target execution uses the existing runner/toolchain resolution in `ysa-driver`"
    );
    println!("  - aarch64 runs default to `qemu-aarch64 -L <sysroot>` when given a sysroot");
    println!("  - `--runner` overrides the default QEMU resolution entirely");
}
