use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use ysa_diagnostics::Severity;
use ysa_driver::{
    BuildProfile, NativeBuildOptions, NativeToolchainOptions, build_native_executable,
    compile_path, host_target, parse_target_name,
};
use ysa_target::Target;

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
        Some("e2e-matrix") => run_e2e_matrix(args.collect()),
        Some("test-all-platforms") => run_test_all_platforms(args.collect()),
        _ => {
            print_usage();
            Ok(())
        }
    }
}

fn run_test_all_platforms(args: Vec<String>) -> Result<(), String> {
    let options = parse_test_all_platforms_options(args)?;
    require_command("cargo")?;
    require_command("clang")?;
    require_command("aarch64-linux-gnu-gcc")?;
    require_command("qemu-aarch64")?;
    let aarch64_sysroot = options
        .aarch64_sysroot
        .map(validate_aarch64_sysroot)
        .unwrap_or_else(resolve_aarch64_sysroot)?;

    println!("==> host workspace tests");
    run_command(
        Command::new("cargo")
            .arg("test")
            .arg("-q")
            .stdin(Stdio::inherit()),
    )?;

    println!("==> aarch64-linux native e2e tests via qemu-aarch64");
    run_command(
        Command::new("cargo")
            .arg("test")
            .arg("-q")
            .arg("-p")
            .arg("ysa-driver")
            .env("YSA_NATIVE_E2E_TARGET", "aarch64-linux")
            .env("YSA_AARCH64_LINUX_SYSROOT", &aarch64_sysroot)
            .stdin(Stdio::inherit()),
    )?;

    println!("all platform tests passed");
    Ok(())
}

#[derive(Debug, Default)]
struct TestAllPlatformsOptions {
    aarch64_sysroot: Option<PathBuf>,
}

fn parse_test_all_platforms_options(args: Vec<String>) -> Result<TestAllPlatformsOptions, String> {
    let mut options = TestAllPlatformsOptions::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--aarch64-sysroot" | "--sysroot" => {
                let Some(value) = iter.next() else {
                    return Err(format!("missing value after `{arg}`"));
                };
                options.aarch64_sysroot = Some(PathBuf::from(value));
            }
            "--help" | "-h" => {
                print_usage();
                return Ok(options);
            }
            other => return Err(format!("unknown test-all-platforms option `{other}`")),
        }
    }
    Ok(options)
}

fn require_command(name: &str) -> Result<(), String> {
    Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("missing required command `{name}`: {error}"))
        .and_then(|status| {
            status
                .success()
                .then_some(())
                .ok_or_else(|| format!("required command `{name}` failed --version"))
        })
}

fn resolve_aarch64_sysroot() -> Result<PathBuf, String> {
    if let Some(value) = env::var_os("YSA_AARCH64_LINUX_SYSROOT") {
        return validate_aarch64_sysroot(PathBuf::from(value));
    }

    let output = Command::new("aarch64-linux-gnu-gcc")
        .arg("-print-sysroot")
        .output()
        .map_err(|error| format!("failed to query aarch64-linux-gnu-gcc sysroot: {error}"))?;
    if output.status.success() {
        let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !value.is_empty() {
            let path = PathBuf::from(value);
            if path.is_dir() {
                return Ok(path);
            }
        }
    }

    ["/usr/aarch64-linux-gnu", "/usr/aarch64-linux-gnu/libc"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_dir())
        .ok_or_else(|| {
            "could not resolve an aarch64 Linux sysroot; pass --aarch64-sysroot or set YSA_AARCH64_LINUX_SYSROOT".to_string()
        })
}

fn validate_aarch64_sysroot(path: PathBuf) -> Result<PathBuf, String> {
    path.is_dir()
        .then_some(path.clone())
        .ok_or_else(|| format!("aarch64 sysroot does not exist: {}", path.display()))
}

fn run_command(command: &mut Command) -> Result<(), String> {
    let rendered = format_command(command);
    let status = command
        .status()
        .map_err(|error| format!("failed to run `{rendered}`: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("command failed: `{rendered}`"))
}

fn format_command(command: &Command) -> String {
    let mut parts = vec![command.get_program().to_string_lossy().into_owned()];
    parts.extend(
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned()),
    );
    parts.join(" ")
}

fn run_e2e(args: Vec<String>) -> Result<(), String> {
    let options = parse_e2e_options(args)?;
    let cases = discover_cases(&repo_root().join("e2e").join("cases"))?;
    if options.list_only {
        print_case_names(&cases);
        return Ok(());
    }
    let selected = select_cases(&cases, &options.selected)?;
    run_cases_for_targets(
        &selected,
        &options.targets,
        options.profile,
        &options.toolchain,
    )
}

fn run_e2e_matrix(args: Vec<String>) -> Result<(), String> {
    let options = parse_e2e_options(args)?;
    let cases = discover_cases(&repo_root().join("e2e").join("cases"))?;
    let selected = select_cases(&cases, E2E_MATRIX_CASES)?;
    if options.list_only {
        print_case_refs(&selected);
        return Ok(());
    }
    run_cases_for_targets(
        &selected,
        &options.targets,
        options.profile,
        &options.toolchain,
    )
}

#[derive(Debug)]
struct E2eOptions {
    targets: Vec<Target>,
    profile: BuildProfile,
    toolchain: NativeToolchainOptions,
    selected: Vec<String>,
    list_only: bool,
}

#[derive(Clone, Debug)]
struct E2eCase {
    suite: String,
    name: String,
    source_path: PathBuf,
    expectation: E2eExpectation,
}

const E2E_MATRIX_CASES: &[&str] = &[
    "main_return/exit_0",
    "main_return/return_42",
    "for_loop/range_inclusive_u8_max_once",
    "pointer/nested_field_write",
    "option/pointer_chain",
    "error/error_catch_recovers",
    "tag/struct_payload_field",
    "struct/imported_nested_comptime_type_call",
];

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
                continue;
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

fn parse_e2e_options(args: Vec<String>) -> Result<E2eOptions, String> {
    let mut targets = Vec::new();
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
                targets.push(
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

    if targets.is_empty() {
        targets.push(
            host_target().map_err(|error| format!("failed to detect host target: {error:?}"))?,
        );
    }

    Ok(E2eOptions {
        targets,
        profile,
        toolchain,
        selected,
        list_only,
    })
}

fn print_case_names(cases: &[E2eCase]) {
    for case in cases {
        println!("{}/{}", case.suite, case.name);
    }
}

fn print_case_refs(cases: &[&E2eCase]) {
    for case in cases {
        println!("{}/{}", case.suite, case.name);
    }
}

fn select_cases<'a>(
    cases: &'a [E2eCase],
    selected: &[impl AsRef<str>],
) -> Result<Vec<&'a E2eCase>, String> {
    if selected.is_empty() {
        return Ok(cases.iter().collect());
    }

    let mut filtered: Vec<&E2eCase> = Vec::with_capacity(selected.len());
    for name in selected {
        let case_name = name.as_ref();
        let Some(case) = cases
            .iter()
            .find(|case| format!("{}/{}", case.suite, case.name) == case_name)
        else {
            return Err(format!("unknown e2e case `{case_name}`"));
        };
        if !filtered
            .iter()
            .any(|existing: &&E2eCase| std::ptr::eq(*existing, case))
        {
            filtered.push(case);
        }
    }

    if filtered.is_empty() {
        return Err("no e2e cases found".to_string());
    }

    Ok(filtered)
}

fn run_cases_for_targets(
    cases: &[&E2eCase],
    targets: &[Target],
    profile: BuildProfile,
    toolchain: &NativeToolchainOptions,
) -> Result<(), String> {
    if cases.is_empty() {
        return Err("no e2e cases found".to_string());
    }

    for &target in targets {
        for case in cases {
            run_case(case, target, profile, toolchain)?;
        }

        println!(
            "e2e: {} case(s) passed for target {}",
            cases.len(),
            format_target(target)
        );
    }

    Ok(())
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

    if !contains_error_diagnostic(&output.diagnostics) {
        return Err(format!(
            "case `{}/{}` produced no error diagnostics but expected compile errors",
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

fn contains_error_diagnostic(diagnostics: &[ysa_diagnostics::Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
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
        _ => panic!("target `{target:?}` does not have a native xtask label"),
    }
}

fn print_usage() {
    println!("usage:");
    println!(
        "  cargo run -p xtask -- e2e [--target <x86_64-linux|aarch64-linux>] [--sysroot <path>] [--runner <cmd...>] [--release] [--list] [case...]"
    );
    println!(
        "  cargo run -p xtask -- e2e-matrix [--target <x86_64-linux|aarch64-linux>] [--sysroot <path>] [--runner <cmd...>] [--release] [--list]"
    );
    println!("  cargo run -p xtask -- test-all-platforms [--aarch64-sysroot <path>]");
    println!();
    println!("notes:");
    println!(
        "  - `e2e` runs any selected cases; `e2e-matrix` runs the curated cross-feature parity set"
    );
    println!("  - aarch64 runs default to `qemu-aarch64 -L <sysroot>` when given a sysroot");
    println!("  - `--runner` overrides the default QEMU resolution entirely");
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ysa_diagnostics::{Diagnostic, Severity};

    use super::{
        E2E_MATRIX_CASES, E2eCase, E2eExpectation, contains_error_diagnostic, select_cases,
    };

    #[test]
    fn compile_error_cases_require_error_severity() {
        let warning = Diagnostic {
            severity: Severity::Warning,
            message: "warning".to_string(),
            span: None,
        };
        let error = Diagnostic::error("error", None);

        assert!(!contains_error_diagnostic(&[warning]));
        assert!(contains_error_diagnostic(&[error]));
    }

    #[test]
    fn select_cases_keeps_requested_order_without_duplicates() {
        let cases = [
            test_case("main_return", "exit_0"),
            test_case("main_return", "return_42"),
            test_case("error", "error_basic"),
        ];

        let selected = select_cases(
            &cases,
            &[
                "error/error_basic",
                "main_return/exit_0",
                "error/error_basic",
            ],
        )
        .unwrap();

        let names = selected
            .into_iter()
            .map(|case| format!("{}/{}", case.suite, case.name))
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["error/error_basic", "main_return/exit_0"]);
    }

    #[test]
    fn matrix_cases_are_unique() {
        let mut sorted = E2E_MATRIX_CASES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), E2E_MATRIX_CASES.len());
    }

    fn test_case(suite: &str, name: &str) -> E2eCase {
        E2eCase {
            suite: suite.to_string(),
            name: name.to_string(),
            source_path: PathBuf::from(format!("{suite}/{name}.ysa")),
            expectation: E2eExpectation::default(),
        }
    }
}
