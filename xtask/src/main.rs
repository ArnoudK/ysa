//! Repository maintenance and end-to-end test commands.

mod benchmarks;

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
    compile_path, compile_path_for_target, host_target, parse_target_name,
};
use ysa_runtime::RuntimeValue;
use ysa_target::Target;

#[global_allocator]
static GLOBAL_ALLOCATOR: ysa_driver::alloc_metrics::CountingAllocator<std::alloc::System> =
    ysa_driver::alloc_metrics::CountingAllocator::new(std::alloc::System);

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
        Some("fuzz-front-end") => run_front_end_fuzz(args.collect()),
        Some("fuzz-mir") => run_mir_fuzz(args.collect()),
        Some("gc-stress") => run_gc_stress(args.collect()),
        Some("benchmark") => benchmarks::run(args.collect()),
        Some("benchmark-compile-child") => benchmarks::run_compile_child(args.collect()),
        _ => {
            print_usage();
            Ok(())
        }
    }
}

fn run_mir_fuzz(args: Vec<String>) -> Result<(), String> {
    let (iterations, initial_seed) = parse_seeded_iterations(args, 10_000, 0x5953_4120_4d49_5221)?;
    let output = ysa_driver::compile_text(
        "<malformed-mir-seed>",
        "main :: proc() i32 { value : i32 = 1 return value }",
    )
    .map_err(|error| error.to_string())?;
    if !output.diagnostics.is_empty() {
        return Err(format!(
            "malformed-MIR seed source produced diagnostics: {:?}",
            output.diagnostics
        ));
    }
    let base = output
        .mir
        .ok_or_else(|| "malformed-MIR seed source produced no MIR".to_string())?;
    let mut state = initial_seed;
    for iteration in 0..iterations {
        let mut malformed = base.as_ref().clone();
        mutate_mir(&mut malformed, next_fuzz_value(&mut state))?;
        if ysa_mir::validate_mir(&malformed).is_ok() {
            return Err(format!(
                "malformed MIR mutation was accepted: seed={initial_seed} iteration={iteration}"
            ));
        }
        if ysa_midend::optimize(malformed.clone()).is_ok() {
            return Err(format!(
                "optimizer accepted malformed MIR: seed={initial_seed} iteration={iteration}"
            ));
        }
        if ysa_runtime::run_main(&malformed).is_ok() {
            return Err(format!(
                "interpreter accepted malformed MIR: seed={initial_seed} iteration={iteration}"
            ));
        }
        if ysa_backend_llvm::emit_llvm_ir(&malformed, &ysa_backend_llvm::CodegenOptions::default())
            .is_ok()
        {
            return Err(format!(
                "LLVM backend accepted malformed MIR: seed={initial_seed} iteration={iteration}"
            ));
        }
    }
    println!("malformed MIR fuzz: {iterations} mutations passed with seed {initial_seed}");
    Ok(())
}

fn parse_seeded_iterations(
    args: Vec<String>,
    default_iterations: u64,
    default_seed: u64,
) -> Result<(u64, u64), String> {
    let mut iterations = default_iterations;
    let mut seed = default_seed;
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--iterations" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--iterations`".to_string())?;
                iterations = value
                    .parse()
                    .map_err(|error| format!("invalid iteration count `{value}`: {error}"))?;
            }
            "--seed" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--seed`".to_string())?;
                seed = value
                    .parse()
                    .map_err(|error| format!("invalid fuzz seed `{value}`: {error}"))?;
            }
            other => return Err(format!("unknown fuzz option `{other}`")),
        }
    }
    if iterations == 0 {
        return Err("iteration count must be greater than zero".to_string());
    }
    Ok((iterations, seed))
}

fn mutate_mir(module: &mut ysa_mir::MirModule, entropy: u64) -> Result<(), String> {
    use ysa_mir::{
        BasicBlockId, LocalId, Operand, Place, PlaceProjections, SourceInfo, Statement, Terminator,
    };

    let function = module
        .functions
        .first_mut()
        .ok_or_else(|| "malformed-MIR seed has no function".to_string())?;
    let block = function
        .blocks
        .first_mut()
        .ok_or_else(|| "malformed-MIR seed function has no block".to_string())?;
    let source = block.statements.first().map_or(
        SourceInfo {
            span: ysa_diagnostics::Span::new(0, 0),
        },
        |statement| match statement {
            Statement::Assign { source, .. } | Statement::Eval { source, .. } => *source,
        },
    );
    match entropy % 10 {
        0 => function.param_count = usize::MAX,
        1 => block.id = BasicBlockId(u32::MAX),
        2 => {
            block.terminator = Terminator::Goto {
                target: BasicBlockId(u32::MAX),
            }
        }
        3 => {
            block.terminator = Terminator::Return {
                source: Some(source),
                value: None,
            }
        }
        4 => {
            block.terminator = Terminator::Return {
                source: Some(source),
                value: Some(Operand::Copy(Place {
                    local: LocalId(u32::MAX),
                    projections: PlaceProjections::new(),
                })),
            }
        }
        mutation => mutate_first_statement(block, source, mutation)?,
    }
    Ok(())
}

fn mutate_first_statement(
    block: &mut ysa_mir::BasicBlock,
    source: ysa_mir::SourceInfo,
    mutation: u64,
) -> Result<(), String> {
    use ysa_mir::{
        CallAbi, CallTarget, Constant, FunctionId, LocalId, Operand, Place, PlaceProjections,
        Projection, Rvalue, Statement,
    };
    use ysa_sema::Type;

    let statement = block
        .statements
        .first_mut()
        .ok_or_else(|| "malformed-MIR seed block has no statement".to_string())?;
    let Statement::Assign { target, value, .. } = statement else {
        return Err("malformed-MIR seed statement is not an assignment".to_string());
    };
    *value = match mutation {
        5 => {
            target.projections.push(Projection::Deref);
            return Ok(());
        }
        6 => Rvalue::Use {
            source,
            ty: Type::Bool,
            operand: Operand::Const(Constant::Bool(true)),
        },
        7 => Rvalue::SliceIndex {
            source,
            element_ty: Type::I32,
            slice: Operand::Const(Constant::Int(1)),
            index: Operand::Const(Constant::Int(0)),
        },
        8 => Rvalue::Call {
            source,
            ty: Type::I32,
            callee: CallTarget::Function(FunctionId(u32::MAX)),
            abi: CallAbi::Ysa,
            safepoint: false,
            args: Box::default(),
        },
        _ => Rvalue::Use {
            source,
            ty: Type::I32,
            operand: Operand::Copy(Place {
                local: LocalId(u32::MAX),
                projections: PlaceProjections::new(),
            }),
        },
    };
    Ok(())
}

fn run_gc_stress(args: Vec<String>) -> Result<(), String> {
    let mut iterations = 1_000_u64;
    let mut target = None;
    let mut toolchain = NativeToolchainOptions::default();
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--iterations" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--iterations`".to_string())?;
                iterations = value.parse().map_err(|error| {
                    format!("invalid GC stress iteration count `{value}`: {error}")
                })?;
            }
            "--target" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--target`".to_string())?;
                target = Some(
                    parse_target_name(&value).ok_or_else(|| format!("unknown target `{value}`"))?,
                );
            }
            "--runner" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--runner`".to_string())?;
                let mut runner = vec![value];
                for next in iter.by_ref() {
                    if next == "--" {
                        break;
                    }
                    runner.push(next);
                }
                toolchain.runner = Some(runner);
            }
            other => return Err(format!("unknown gc-stress option `{other}`")),
        }
    }
    if iterations == 0 {
        return Err("GC stress iteration count must be greater than zero".to_string());
    }
    let target = match target {
        Some(target) => target,
        None => {
            host_target().map_err(|error| format!("failed to detect host target: {error:?}"))?
        }
    };
    let source_path = repo_root().join("e2e/cases/gc/concurrent_stress.ysa");
    let output_path = unique_temp_dir("ysa-gc-stress").join("concurrent-stress");
    let artifact = build_native_executable(
        source_path
            .to_str()
            .ok_or_else(|| format!("non-utf8 path {}", source_path.display()))?,
        &NativeBuildOptions {
            target,
            output_path: Some(output_path),
            profile: BuildProfile::Release,
            toolchain,
            ..NativeBuildOptions::default()
        },
    )
    .map_err(|error| format!("failed to build the threaded GC stress workload: {error:?}"))?;

    for iteration in 0..iterations {
        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .map_err(|error| {
                format!(
                    "GC stress iteration {iteration} failed to execute {}: {error}",
                    artifact.execution_plan.program
                )
            })?;
        if output.status.code() != Some(9) || !output.stdout.is_empty() || !output.stderr.is_empty()
        {
            return Err(format!(
                "GC stress iteration {iteration} disagreed: status={:?}, stdout={:?}, stderr={:?}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    println!(
        "threaded GC stress: {iterations} iteration(s) passed for {}",
        format_target(target)
    );
    Ok(())
}

fn run_front_end_fuzz(args: Vec<String>) -> Result<(), String> {
    let (iterations, mut seed) = parse_seeded_iterations(args, 10_000, 0x5953_4120_4655_5a5a)?;
    let initial_seed = seed;
    for iteration in 0..iterations {
        let source = fuzz_source(&mut seed);
        let path = format!("<fuzz seed={initial_seed} iteration={iteration}>");
        let _output = ysa_driver::compile_text(path, source).map_err(|error| error.to_string())?;
    }
    println!("front-end fuzz: {iterations} inputs passed with seed {initial_seed}");
    Ok(())
}

fn fuzz_source(state: &mut u64) -> String {
    const TOKENS: &[&str] = &[
        "main",
        "proc",
        "struct",
        "tag",
        "error",
        "protocol",
        "match",
        "while",
        "for",
        "return",
        "break",
        "continue",
        "defer",
        "give",
        "try",
        "catch",
        "orelse",
        "mut",
        "i32",
        "u8",
        "bool",
        "void",
        "@import",
        "@target",
        "@alloc",
        "::",
        ":=",
        ":",
        "=",
        "!",
        "?",
        "^",
        "[]",
        "[*]",
        ".",
        "..",
        "..=",
        "+",
        "-",
        "*",
        "/",
        "%",
        "==",
        "!=",
        "<",
        ">",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        ",",
        "\n",
        "\"x\"",
        "0",
        "1",
        "255",
        "_",
        ";comment\n",
    ];
    let token_count = usize::try_from(next_fuzz_value(state) % 96).unwrap_or(0);
    let mut source = String::new();
    for _ in 0..token_count {
        let index = usize::try_from(next_fuzz_value(state) % TOKENS.len() as u64).unwrap_or(0);
        source.push_str(TOKENS[index]);
        if next_fuzz_value(state).is_multiple_of(4) {
            source.push('\n');
        } else {
            source.push(' ');
        }
    }
    source
}

fn next_fuzz_value(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn run_test_all_platforms(args: Vec<String>) -> Result<(), String> {
    if let Some(argument) = args.into_iter().next() {
        return Err(format!("unknown test-all-platforms option `{argument}`"));
    }
    require_command("cargo")?;
    require_command("clang")?;
    require_command("aarch64-linux-gnu-gcc")?;
    require_command("qemu-aarch64")?;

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
            .stdin(Stdio::inherit()),
    )?;

    println!("all platform tests passed");
    Ok(())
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
    if case.expectation.runs_in_interpreter() {
        run_interpreter_case(case, target)?;
    }
    let executable_extension = target.executable_extension().ok_or_else(|| {
        format!(
            "target `{}` does not emit native executables",
            target.name()
        )
    })?;
    let output_path = unique_temp_dir("ysa-e2e")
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
        "  cargo run -p xtask -- e2e [--target <x86_64-linux|aarch64-linux>] [--runner <cmd...>] [--release] [--list] [case...]"
    );
    println!(
        "  cargo run -p xtask -- e2e-matrix [--target <x86_64-linux|aarch64-linux>] [--runner <cmd...>] [--release] [--list]"
    );
    println!("  cargo run -p xtask -- test-all-platforms");
    println!("  cargo run -p xtask -- fuzz-front-end [--iterations <count>] [--seed <u64>]");
    println!("  cargo run -p xtask -- fuzz-mir [--iterations <count>] [--seed <u64>]");
    println!("  cargo run -p xtask -- benchmark [--quick] [--no-check]");
    println!(
        "  cargo run -p xtask -- gc-stress [--iterations <count>] [--target <x86_64-linux|aarch64-linux>] [--runner <cmd...>]"
    );
    println!();
    println!("notes:");
    println!(
        "  - `e2e` runs any selected cases; `e2e-matrix` runs the curated cross-feature parity set"
    );
    println!("  - aarch64 runs use the runtime discovered from the installed cross toolchain");
    println!("  - `--runner` overrides the default QEMU resolution entirely");
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use ysa_diagnostics::{Diagnostic, DiagnosticKind, Severity};

    use super::{E2eCase, E2eExpectation, contains_error_diagnostic, select_cases};

    #[test]
    fn compile_error_cases_require_error_severity() {
        let warning = Diagnostic::from_kind(
            Severity::Warning,
            DiagnosticKind::ParseError {
                message: "warning".to_string(),
            },
            None,
        );
        let error = Diagnostic::parse_error("error", None);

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
        .unwrap_or_else(|error| panic!("test case selection must succeed: {error}"));

        let names = selected
            .into_iter()
            .map(|case| format!("{}/{}", case.suite, case.name))
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["error/error_basic", "main_return/exit_0"]);
    }

    #[test]
    fn compiler_module_size_budgets_prevent_monolith_regressions() {
        let root = workspace_root();
        let budgets = [
            ("crates/ysa-sema/src/comptime.rs", 1_300),
            ("crates/ysa-db/src/lib.rs", 1_200),
            ("crates/ysa-alloc-runtime/src/lib.rs", 1_200),
            ("crates/ysa-backend-llvm/src/function_lowerer.rs", 900),
            ("crates/ysa-mir/src/lower.rs", 1_550),
            ("crates/ysa-runtime/src/eval.rs", 1_850),
        ];

        for (relative_path, maximum_lines) in budgets {
            let source = read_workspace_file(&root, relative_path);
            let line_count = source.lines().count();
            assert!(
                line_count <= maximum_lines,
                "architecture budget exceeded: `{relative_path}` has {line_count} lines; maximum is {maximum_lines}"
            );
        }
    }

    #[test]
    fn extracted_modules_use_explicit_imports() {
        let root = workspace_root();
        let modules = [
            "crates/ysa-sema/src/comptime/lowering.rs",
            "crates/ysa-sema/src/comptime/instantiate.rs",
            "crates/ysa-sema/src/comptime/support.rs",
            "crates/ysa-sema/src/comptime/comptime_collector.rs",
            "crates/ysa-db/src/completion_context.rs",
            "crates/ysa-db/src/ide_queries.rs",
            "crates/ysa-alloc-runtime/src/ffi.rs",
            "crates/ysa-alloc-runtime/src/stack_maps.rs",
            "crates/ysa-backend-llvm/src/function_lowerer.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_alloc.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_values.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_rvalue.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_ops.rs",
        ];

        for relative_path in modules {
            let source = read_workspace_file(&root, relative_path);
            assert!(
                !source.contains("use super::*;"),
                "extracted module `{relative_path}` must declare its parent-module dependencies explicitly"
            );
        }
    }

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap_or_else(|| panic!("xtask manifest directory must have a workspace parent"))
            .to_path_buf()
    }

    fn read_workspace_file(root: &Path, relative_path: &str) -> String {
        let path = root.join(relative_path);
        fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "failed to read architecture input `{}`: {error}",
                path.display()
            )
        })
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
