use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use ysa_backend_llvm::Target;
use ysa_driver::{
    BuildProfile, NativeBuildOptions, NativeToolchainOptions, build_native_executable, host_target,
    parse_target_name,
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

    let cases = discover_cases(&repo_root().join("e2e"))?;
    if list_only {
        for case in &cases {
            println!("{}", case.name);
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
            let Some(case) = cases.iter().find(|case| case.name == name) else {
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
    name: String,
    source_path: PathBuf,
    expectation: E2eExpectation,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct E2eExpectation {
    #[serde(default)]
    stdout: String,
    #[serde(default)]
    stderr: String,
    #[serde(default)]
    status: i32,
    #[serde(default)]
    args: Vec<String>,
}

fn discover_cases(dir: &Path) -> Result<Vec<E2eCase>, String> {
    let entries = fs::read_dir(dir)
        .map_err(|error| format!("failed to read e2e directory {}: {error}", dir.display()))?;
    let mut cases = Vec::new();

    for entry in entries {
        let entry = entry.map_err(|error| format!("failed to read e2e entry: {error}"))?;
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("ysa") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        let expectation_path = path.with_extension("toml");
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
            name: stem.to_string(),
            source_path: path,
            expectation,
        });
    }

    cases.sort_by(|lhs, rhs| lhs.name.cmp(&rhs.name));
    Ok(cases)
}

fn run_case(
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
    .map_err(|error| format!("case `{}` failed to build: {error:?}", case.name))?;

    let output = Command::new(&artifact.execution_plan.program)
        .args(&artifact.execution_plan.args)
        .args(&case.expectation.args)
        .output()
        .map_err(|error| {
            format!(
                "case `{}` failed to run {}: {error}",
                case.name, artifact.execution_plan.program
            )
        })?;

    let status = output.status.code().unwrap_or(1);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if status != case.expectation.status {
        return Err(format!(
            "case `{}` returned status {}, expected {}",
            case.name, status, case.expectation.status
        ));
    }
    if stdout != case.expectation.stdout {
        return Err(format!(
            "case `{}` produced unexpected stdout\nexpected: {:?}\nactual:   {:?}",
            case.name, case.expectation.stdout, stdout
        ));
    }
    if stderr != case.expectation.stderr {
        return Err(format!(
            "case `{}` produced unexpected stderr\nexpected: {:?}\nactual:   {:?}",
            case.name, case.expectation.stderr, stderr
        ));
    }

    println!("pass [{}] {}", format_target(target), case.name);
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
