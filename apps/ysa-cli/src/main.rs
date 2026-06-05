use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::Command,
    process::ExitCode,
};

use ysa_diagnostics::Diagnostic;
use ysa_driver::{
    BuildProfile, NativeBuildError, NativeBuildOptions, NativeToolchainOptions,
    alloc_metrics::CountingAllocator, build_defaults_for_input, build_native_executable,
    compile_path, compile_text, parse_backend_name, parse_profile_name, parse_target_name,
};
use ysa_format::{FormatError, format_source};

#[global_allocator]
static GLOBAL_ALLOCATOR: CountingAllocator<std::alloc::System> =
    CountingAllocator::new(std::alloc::System);

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".to_string());

    match command.as_str() {
        "check" => command_check(args.next()),
        "build" => command_build(args.next()),
        "fmt" => command_fmt(args.next()),
        "run" => command_run(args.next()),
        "lsp" => command_lsp(),
        "repl" => command_repl(args.collect()),
        "dump-syntax" => command_dump(args.next(), DumpMode::Syntax),
        "dump-typed" => command_dump(args.next(), DumpMode::Typed),
        "dump-mir" => command_dump(args.next(), DumpMode::Mir),
        "help" | "--help" | "-h" => {
            print_usage();
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown command `{other}`");
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn command_check(path: Option<String>) -> ExitCode {
    let Some(path) = path else {
        print_usage();
        return ExitCode::from(2);
    };
    let output = match compile_file(&path) {
        Ok(output) => output,
        Err(code) => return code,
    };
    emit_diagnostics(&output.source, &output.diagnostics);
    exit_from_diagnostics(output.diagnostics.is_empty())
}

fn command_build(path: Option<String>) -> ExitCode {
    let Some(path) = path else {
        print_usage();
        return ExitCode::from(2);
    };
    let args = env::args().skip(3).collect::<Vec<_>>();
    let options = match parse_build_options(&path, args) {
        Ok(options) => options,
        Err(code) => return code,
    };
    match build_native_executable(&path, &options) {
        Ok(artifact) => {
            println!("{}", artifact.executable_path.display());
            ExitCode::SUCCESS
        }
        Err(error) => emit_native_build_error(&path, error),
    }
}

fn command_fmt(path: Option<String>) -> ExitCode {
    let Some(path) = path else {
        print_usage();
        return ExitCode::from(2);
    };

    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("failed to read {path}: {err}");
            return ExitCode::from(1);
        }
    };

    let formatted = match format_source(&source) {
        Ok(formatted) => formatted,
        Err(FormatError::Parse(diagnostics)) => {
            emit_diagnostics(
                &ysa_diagnostics::SourceFile::new(&path, &source),
                &diagnostics,
            );
            return ExitCode::from(1);
        }
    };

    if let Err(err) = fs::write(&path, formatted) {
        eprintln!("failed to write {path}: {err}");
        return ExitCode::from(1);
    }

    ExitCode::SUCCESS
}

fn command_run(path: Option<String>) -> ExitCode {
    let Some(path) = path else {
        print_usage();
        return ExitCode::from(2);
    };
    let args = env::args().skip(3).collect::<Vec<_>>();
    let (options, program_args) = match parse_run_options(&path, args) {
        Ok(options) => options,
        Err(code) => return code,
    };
    match build_native_executable(&path, &options) {
        Ok(artifact) => {
            let output = match Command::new(&artifact.execution_plan.program)
                .args(&artifact.execution_plan.args)
                .args(&program_args)
                .output()
            {
                Ok(output) => output,
                Err(error) => {
                    eprintln!("failed to run {}: {error}", artifact.execution_plan.program);
                    return ExitCode::from(1);
                }
            };
            if !output.stdout.is_empty() {
                print!("{}", String::from_utf8_lossy(&output.stdout));
            }
            if !output.stderr.is_empty() {
                eprint!("{}", String::from_utf8_lossy(&output.stderr));
            }
            if output.status.success() {
                ExitCode::SUCCESS
            } else {
                output
                    .status
                    .code()
                    .and_then(|code| u8::try_from(code).ok())
                    .map(ExitCode::from)
                    .unwrap_or(ExitCode::from(1))
            }
        }
        Err(error) => emit_native_build_error(&path, error),
    }
}

fn command_lsp() -> ExitCode {
    match ysa_lsp::run_stdio() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ysa lsp failed: {error}");
            ExitCode::from(1)
        }
    }
}

fn command_repl(args: Vec<String>) -> ExitCode {
    let mut load_path = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-l" | "--load" => {
                let Some(path) = iter.next() else {
                    eprintln!("missing file after `{arg}`");
                    return ExitCode::from(2);
                };
                load_path = Some(path);
            }
            other => {
                eprintln!("unknown repl flag `{other}`");
                return ExitCode::from(2);
            }
        }
    }

    println!("ysa repl prototype");
    println!("enter a complete source unit, then an empty line to compile it");

    if let Some(path) = load_path {
        match fs::read_to_string(&path) {
            Ok(source) => {
                println!("loaded {path}");
                print_repl_result(&path, source);
            }
            Err(err) => {
                eprintln!("failed to read {path}: {err}");
                return ExitCode::from(1);
            }
        }
    }

    let mut buffer = String::new();
    loop {
        print!("ysa> ");
        let _ = io::stdout().flush();

        let mut line = String::new();
        if io::stdin().read_line(&mut line).is_err() {
            break;
        }

        if line.trim().is_empty() {
            if buffer.trim().is_empty() {
                break;
            }
            print_repl_result("<repl>", buffer.clone());
            buffer.clear();
            continue;
        }

        buffer.push_str(&line);
    }

    ExitCode::SUCCESS
}

fn command_dump(path: Option<String>, mode: DumpMode) -> ExitCode {
    let Some(path) = path else {
        print_usage();
        return ExitCode::from(2);
    };
    let output = match compile_file(&path) {
        Ok(output) => output,
        Err(code) => return code,
    };
    emit_diagnostics(&output.source, &output.diagnostics);

    match mode {
        DumpMode::Syntax => println!("{:#?}", output.syntax),
        DumpMode::Typed => println!("{:#?}", output.typed),
        DumpMode::Mir => println!("{:#?}", output.mir),
    }
    exit_from_diagnostics(output.diagnostics.is_empty())
}

fn compile_file(path: &str) -> Result<ysa_driver::CompileOutput, ExitCode> {
    match compile_path(path) {
        Ok(output) => Ok(output),
        Err(err) => {
            eprintln!("failed to compile {path}: {err}");
            Err(ExitCode::from(1))
        }
    }
}

fn emit_diagnostics(source: &ysa_diagnostics::SourceFile, diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        eprintln!("{}", diagnostic.render(source));
    }
}

fn print_repl_result(path: &str, source: String) {
    let output = compile_text(path, source);
    if output.diagnostics.is_empty() {
        println!("{:#?}", output.mir);
    } else {
        for diagnostic in output.diagnostics {
            println!("{}", diagnostic.render(&output.source));
        }
    }
}

fn exit_from_diagnostics(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn print_usage() {
    eprintln!("usage:");
    eprintln!("  ysa check <file.ysa>");
    eprintln!("  ysa build <file.ysa>");
    eprintln!("  ysa fmt <file.ysa>");
    eprintln!("  ysa run <file.ysa>");
    eprintln!(
        "    flags: [--target <triple>] [--backend <name>] [--profile <name>|--release] [--linker <path>] [--sysroot <path>] [--link-arg <arg>] [--runner <cmd...>] [-o <path>]"
    );
    eprintln!(
        "    project config: nearest ysa.toml, with build defaults and target sections overridden by CLI flags"
    );
    eprintln!("  ysa repl [-l file.ysa]");
    eprintln!("  ysa lsp");
    eprintln!("  ysa dump-syntax <file.ysa>");
    eprintln!("  ysa dump-typed <file.ysa>");
    eprintln!("  ysa dump-mir <file.ysa>");
}

fn parse_build_options(path: &str, args: Vec<String>) -> Result<NativeBuildOptions, ExitCode> {
    parse_native_options(path, args, true).map(|(options, _)| options)
}

fn parse_run_options(
    path: &str,
    args: Vec<String>,
) -> Result<(NativeBuildOptions, Vec<String>), ExitCode> {
    parse_native_options(path, args, false)
}

fn parse_native_options(
    path: &str,
    args: Vec<String>,
    allow_output: bool,
) -> Result<(NativeBuildOptions, Vec<String>), ExitCode> {
    let defaults = match build_defaults_for_input(path) {
        Ok(defaults) => defaults,
        Err(NativeBuildError::Unsupported(message) | NativeBuildError::Config(message)) => {
            eprintln!("{message}");
            return Err(ExitCode::from(1));
        }
        Err(_) => {
            eprintln!("failed to determine build defaults");
            return Err(ExitCode::from(1));
        }
    };
    let mut target = defaults.target;
    let mut backend = defaults.backend;
    let mut profile = defaults.profile;
    let mut output_path = None;
    let mut toolchain = NativeToolchainOptions::default();
    let mut program_args = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--target" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--target`");
                    return Err(ExitCode::from(2));
                };
                target = match parse_target_name(&value) {
                    Some(target) => target,
                    None => {
                        eprintln!("unknown target `{value}`");
                        return Err(ExitCode::from(2));
                    }
                };
            }
            "--backend" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--backend`");
                    return Err(ExitCode::from(2));
                };
                backend = match parse_backend_name(&value) {
                    Some(backend) => backend,
                    None => {
                        eprintln!("unknown backend `{value}`");
                        return Err(ExitCode::from(2));
                    }
                };
            }
            "--profile" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--profile`");
                    return Err(ExitCode::from(2));
                };
                profile = match parse_profile_name(&value) {
                    Some(profile) => profile,
                    None => {
                        eprintln!("unknown profile `{value}`");
                        return Err(ExitCode::from(2));
                    }
                };
            }
            "--release" => {
                profile = BuildProfile::Release;
            }
            "-o" | "--output" if allow_output => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `{arg}`");
                    return Err(ExitCode::from(2));
                };
                output_path = Some(PathBuf::from(value));
            }
            "--linker" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--linker`");
                    return Err(ExitCode::from(2));
                };
                toolchain.linker = Some(PathBuf::from(value));
            }
            "--sysroot" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--sysroot`");
                    return Err(ExitCode::from(2));
                };
                toolchain.sysroot = Some(PathBuf::from(value));
            }
            "--link-arg" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--link-arg`");
                    return Err(ExitCode::from(2));
                };
                toolchain.link_args.push(value);
            }
            "--runner" => {
                let Some(value) = iter.next() else {
                    eprintln!("missing value after `--runner`");
                    return Err(ExitCode::from(2));
                };
                let mut runner = vec![value];
                while let Some(next) = iter.next() {
                    if next == "--" {
                        program_args.extend(iter.by_ref());
                        break;
                    }
                    runner.push(next);
                }
                toolchain.runner = Some(runner);
                if !program_args.is_empty() {
                    break;
                }
            }
            "-o" | "--output" => {
                eprintln!("`{arg}` is only supported for `ysa build`");
                return Err(ExitCode::from(2));
            }
            "--" => {
                program_args.extend(iter);
                break;
            }
            other => {
                eprintln!("unknown flag `{other}`");
                return Err(ExitCode::from(2));
            }
        }
    }
    Ok((
        NativeBuildOptions {
            target,
            output_path,
            backend,
            profile,
            llvm: Default::default(),
            toolchain,
        },
        program_args,
    ))
}

fn emit_native_build_error(path: &str, error: NativeBuildError) -> ExitCode {
    match error {
        NativeBuildError::Io(error) => {
            eprintln!("failed to build {path}: {error}");
        }
        NativeBuildError::Diagnostics(diagnostics) => match compile_path(path) {
            Ok(output) => emit_diagnostics(&output.source, &diagnostics),
            Err(error) => eprintln!("failed to render diagnostics for {path}: {error}"),
        },
        NativeBuildError::Backend {
            error,
            llvm_ir_path,
        } => {
            eprintln!("backend error: {error:?}");
            if let Some(path) = llvm_ir_path {
                eprintln!("saved LLVM IR to {}", path.display());
            }
        }
        NativeBuildError::Config(message) => {
            eprintln!("{message}");
        }
        NativeBuildError::Unsupported(message) => {
            eprintln!("{message}");
        }
        NativeBuildError::LinkFailed { command, stderr } => {
            eprintln!("link failed: {command}");
            if !stderr.trim().is_empty() {
                eprintln!("{stderr}");
            }
        }
    }
    ExitCode::from(1)
}

enum DumpMode {
    Syntax,
    Typed,
    Mir,
}
