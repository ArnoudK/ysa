//! End-to-end corpus discovery, selection, and runtime conformance.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use serde::Deserialize;
use ysa_diagnostics::Severity;
use ysa_driver::{
    BuildProfile, LinkMode, NativeBuildOptions, NativeLinkOptions, NativeToolchainOptions,
    build_native_executable, compile_path, compile_path_for_target, host_target, parse_target_name,
};
use ysa_runtime::RuntimeValue;
use ysa_target::Target;

use crate::support::{TempDir, command_output_with_timeout, repo_root};

pub(super) fn run(args: Vec<String>) -> Result<(), String> {
    let options = parse_e2e_options(args)?;
    let cases = discover_repository_cases()?;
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

pub(super) fn run_matrix(args: Vec<String>) -> Result<(), String> {
    let options = parse_e2e_options(args)?;
    let cases = discover_repository_cases()?;
    let selected = select_cases(&cases, &options.selected)?;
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

impl E2eCase {
    /// Returns whether the case applies to `target` when the expectation
    /// restricts itself to an explicit target list.
    fn applies_to(&self, target: Target) -> bool {
        self.expectation
            .targets
            .as_deref()
            .is_none_or(|targets| targets.iter().any(|name| name == target.config_name()))
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
struct E2eExpectation {
    #[serde(default)]
    targets: Option<Vec<String>>,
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
    #[serde(default)]
    nolibc: bool,
    dynamic_linker: Option<String>,
    interpreter: Option<bool>,
    interpreter_reason: Option<String>,
}

impl E2eExpectation {
    fn runs_in_interpreter(&self) -> bool {
        self.interpreter.unwrap_or_else(|| {
            self.kind == E2eExpectationKind::Run
                && self.args.is_empty()
                && self.stdout.is_empty()
                && self.stderr.is_empty()
        })
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum E2eExpectationKind {
    #[default]
    Run,
    CompileError,
}

/// Suite subdirectory holding modules that cases import; its files are not cases.
const SUPPORT_DIR: &str = "_support";

/// Corpus-root directory holding runtime data files that cases read; it is not a suite.
const FIXTURES_DIR: &str = "fixtures";

fn discover_repository_cases() -> Result<Vec<E2eCase>, String> {
    let root = repo_root()?;
    let mut cases = discover_cases(&root.join("e2e").join("cases"))?;
    cases.extend(discover_cases(&root.join("examples").join("tests"))?);
    cases.sort_by(|lhs, rhs| {
        lhs.suite
            .cmp(&rhs.suite)
            .then_with(|| lhs.name.cmp(&rhs.name))
    });
    Ok(cases)
}

/// Discovers `<suite>/<case>.ysa` + `<suite>/<case>.toml` pairs under `dir`.
///
/// Every other entry is an error so a misnamed or orphaned case can never be skipped silently:
/// helper modules belong in `<suite>/_support/`, runtime data in `<root>/fixtures/`.
fn discover_cases(dir: &Path) -> Result<Vec<E2eCase>, String> {
    let mut cases = Vec::new();
    for suite_path in read_dir_paths(dir)? {
        let suite_name = utf8_file_name(&suite_path)?;
        if !suite_path.is_dir() {
            return Err(format!(
                "unexpected file {} in the e2e corpus root; cases belong in suite directories",
                suite_path.display()
            ));
        }
        if suite_name == FIXTURES_DIR {
            continue;
        }
        discover_suite(&suite_path, suite_name, &mut cases)?;
    }
    cases.sort_by(|lhs, rhs| {
        lhs.suite
            .cmp(&rhs.suite)
            .then_with(|| lhs.name.cmp(&rhs.name))
    });
    Ok(cases)
}

fn discover_suite(
    suite_path: &Path,
    suite_name: &str,
    cases: &mut Vec<E2eCase>,
) -> Result<(), String> {
    for path in read_dir_paths(suite_path)? {
        let file_name = utf8_file_name(&path)?;
        if path.is_dir() {
            if file_name == SUPPORT_DIR {
                continue;
            }
            return Err(format!(
                "unexpected directory {} in e2e suite `{suite_name}`; helper modules belong in `{SUPPORT_DIR}/`",
                path.display()
            ));
        }
        match path.extension().and_then(|value| value.to_str()) {
            Some("ysa") => cases.push(read_case(&path, suite_name)?),
            Some("toml") if path.with_extension("ysa").is_file() => {}
            Some("toml") => {
                return Err(format!(
                    "e2e expectation {} has no matching `.ysa` source",
                    path.display()
                ));
            }
            _ => {
                return Err(format!(
                    "unexpected file {} in e2e suite `{suite_name}`; suites contain only `.ysa` cases with `.toml` expectations",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn read_case(source_path: &Path, suite_name: &str) -> Result<E2eCase, String> {
    let case_name = source_path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| format!("non-utf8 e2e case name {}", source_path.display()))?;
    let expectation_path = source_path.with_extension("toml");
    if !expectation_path.is_file() {
        return Err(format!(
            "e2e source {} has no expectation {}; add one, or move a helper module to `{suite_name}/{SUPPORT_DIR}/`",
            source_path.display(),
            expectation_path.display()
        ));
    }
    let expectation_source = fs::read_to_string(&expectation_path).map_err(|error| {
        format!(
            "failed to read expectation {}: {error}",
            expectation_path.display()
        )
    })?;
    let expectation = toml::from_str::<E2eExpectation>(&expectation_source).map_err(|error| {
        format!(
            "failed to parse expectation {}: {error}",
            expectation_path.display()
        )
    })?;
    if expectation.kind == E2eExpectationKind::Run
        && expectation.interpreter == Some(false)
        && expectation
            .interpreter_reason
            .as_deref()
            .is_none_or(str::is_empty)
    {
        return Err(format!(
            "expectation {} disables interpreter conformance without `interpreter_reason`",
            expectation_path.display()
        ));
    }
    Ok(E2eCase {
        suite: suite_name.to_string(),
        name: case_name.to_string(),
        source_path: source_path.to_path_buf(),
        expectation,
    })
}

fn read_dir_paths(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir)
        .map_err(|error| format!("failed to read e2e directory {}: {error}", dir.display()))?;
    let mut paths = entries
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("failed to read an entry of {}: {error}", dir.display()))?;
    paths.sort();
    Ok(paths)
}

fn utf8_file_name(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| format!("non-utf8 e2e path {}", path.display()))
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
            "--runner" => {
                let Some(value) = iter.next() else {
                    return Err("missing value after `--runner`".to_string());
                };
                let mut runner = vec![value];
                for next in iter.by_ref() {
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
        let applicable: Vec<&E2eCase> = cases
            .iter()
            .copied()
            .filter(|case| case.applies_to(target))
            .collect();
        if applicable.is_empty() {
            continue;
        }
        let passed = applicable.len();
        for case in applicable {
            run_case(case, target, profile, toolchain)?;
        }

        println!(
            "e2e: {passed} case(s) passed for target {}",
            target.config_name()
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
        target.config_name(),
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
    if case.expectation.dynamic_linker.is_some() && !case.expectation.nolibc {
        return Err(format!(
            "case `{}/{}` configures a dynamic linker without `nolibc = true`",
            case.suite, case.name
        ));
    }
    if case.expectation.runs_in_interpreter() {
        run_interpreter_case(case, target)?;
    }
    let executable_extension = target.executable_extension().ok_or_else(|| {
        format!(
            "target `{}` does not emit native executables",
            target.name()
        )
    })?;
    let build_dir = TempDir::new("ysa-e2e")?;
    let output_path = build_dir
        .path()
        .join(case.name.replace('-', "_"))
        .with_extension(executable_extension);
    let artifact = build_native_executable(
        case.source_path
            .to_str()
            .ok_or_else(|| format!("non-utf8 path {}", case.source_path.display()))?,
        &NativeBuildOptions {
            target,
            output_path: Some(output_path),
            profile,
            toolchain: toolchain.clone(),
            link_mode: if case.expectation.nolibc {
                LinkMode::Kernel
            } else {
                LinkMode::Libc
            },
            link: NativeLinkOptions {
                dynamic_linker: case
                    .expectation
                    .dynamic_linker
                    .as_deref()
                    .map(PathBuf::from),
                ..NativeLinkOptions::default()
            },
            ..NativeBuildOptions::default()
        },
    )
    .map_err(|error| {
        format!(
            "case `{}/{}` failed to build: {error:?}",
            case.suite, case.name
        )
    })?;

    let mut command = Command::new(&artifact.execution_plan.program);
    command
        .args(&artifact.execution_plan.args)
        .args(&case.expectation.args);
    let output =
        command_output_with_timeout(&mut command, Duration::from_mins(1)).map_err(|error| {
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

fn run_interpreter_case(case: &E2eCase, target: Target) -> Result<(), String> {
    if !case.expectation.args.is_empty()
        || !case.expectation.stdout.is_empty()
        || !case.expectation.stderr.is_empty()
    {
        return Err(format!(
            "conformance case `{}/{}` cannot use args, stdout, or stderr because the MIR runtime has no process I/O",
            case.suite, case.name
        ));
    }
    let output = compile_path_for_target(
        case.source_path
            .to_str()
            .ok_or_else(|| format!("non-utf8 path {}", case.source_path.display()))?,
        target,
    )
    .map_err(|error| {
        format!(
            "conformance case `{}/{}` failed to compile for the MIR runtime: {error}",
            case.suite, case.name
        )
    })?;
    if !output.diagnostics.is_empty() {
        return Err(format!(
            "conformance case `{}/{}` produced compiler diagnostics for the MIR runtime: {:?}",
            case.suite, case.name, output.diagnostics
        ));
    }
    let mir = output.mir.ok_or_else(|| {
        format!(
            "conformance case `{}/{}` produced no MIR",
            case.suite, case.name
        )
    })?;
    let value = ysa_runtime::run_main(&mir).map_err(|error| {
        format!(
            "conformance case `{}/{}` failed in the MIR runtime: {}",
            case.suite,
            case.name,
            error.render(Some(&output.source))
        )
    })?;
    let status = match value {
        RuntimeValue::Int(value) => i32::try_from(value)
            .map(|value| value.rem_euclid(256))
            .map_err(|_| {
                format!(
                    "conformance case `{}/{}` returned `{value}`, outside the process status range",
                    case.suite, case.name
                )
            })?,
        RuntimeValue::Unit => 0,
        other => {
            return Err(format!(
                "conformance case `{}/{}` returned non-status value `{other:?}`",
                case.suite, case.name
            ));
        }
    };
    if status != case.expectation.status {
        return Err(format!(
            "conformance case `{}/{}` returned {status} in the MIR runtime, expected {}",
            case.suite, case.name, case.expectation.status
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
        .locate(&output.diagnostics)
        .iter()
        .map(ysa_driver::SourceDiagnostic::render)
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

#[cfg(test)]
#[path = "e2e_tests.rs"]
mod tests;
