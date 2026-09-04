//! Command-line interface for checking, formatting, building, running, and inspecting YSA code.

use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    io::{self, Write},
    path::PathBuf,
    process::Command,
    process::ExitCode,
};

use ysa_diagnostics::Diagnostic;
use ysa_driver::{
    BuildProfile, LinkMode, NativeBuildError, NativeBuildOptions, NativeLibraryKind,
    NativeLinkOptions, NativeLlvmOptions, NativeToolchainOptions, alloc_metrics::CountingAllocator,
    build_defaults_for_input, build_native_executable, build_native_executable_from_source,
    build_native_library, compile_path_for_target, compile_text, host_target, parse_backend_name,
    parse_profile_name, parse_target_name, resolve_project_manifest, write_project_lockfile,
};
use ysa_format::{FormatError, format_source};
use ysa_syntax::{ItemSyntax, TestSyntax, parse};

#[global_allocator]
static GLOBAL_ALLOCATOR: CountingAllocator<std::alloc::System> =
    CountingAllocator::new(std::alloc::System);

fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".to_string());
    let args = args.collect::<Vec<_>>();

    match command.as_str() {
        "init" => command_init(args.first().cloned()),
        "check" => command_check(args),
        "build" => command_build(args),
        "fmt" => command_fmt(args),
        "run" => command_run(args),
        "test" => command_test(args),
        "doc" => command_doc(args),
        "lsp" => command_lsp(),
        "repl" => command_repl(args),
        "dump-syntax" => command_dump(args.first().cloned(), &DumpMode::Syntax),
        "dump-typed" => command_dump(args.first().cloned(), &DumpMode::Typed),
        "dump-mir" => command_dump(args.first().cloned(), &DumpMode::Mir),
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

fn command_check(args: Vec<String>) -> ExitCode {
    let (input, target_name, remaining) = split_project_selection(args);
    if !remaining.is_empty() {
        eprintln!("unknown flag `{}`", remaining[0]);
        return ExitCode::from(2);
    }
    let path = match resolve_source_input(input.as_deref(), target_name.as_deref()) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let output = match compile_file(&path) {
        Ok(output) => output,
        Err(code) => return code,
    };
    emit_compile_diagnostics(&output, &output.diagnostics);
    exit_from_diagnostics(output.diagnostics.is_empty())
}

fn command_doc(args: Vec<String>) -> ExitCode {
    let mut input = None;
    let mut target_name = None;
    let mut output_dir = PathBuf::from("ysa-docs");
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--bin" => {
                let Some(name) = iter.next() else {
                    eprintln!("missing value after `--bin`");
                    return ExitCode::from(2);
                };
                target_name = Some(name);
            }
            "-o" | "--output" => {
                let Some(path) = iter.next() else {
                    eprintln!("missing value after `{argument}`");
                    return ExitCode::from(2);
                };
                output_dir = PathBuf::from(path);
            }
            flag if flag.starts_with('-') => {
                eprintln!("unknown doc flag `{flag}`");
                return ExitCode::from(2);
            }
            path if input.replace(path.to_string()).is_some() => {
                eprintln!("ysa doc accepts at most one file or project path");
                return ExitCode::from(2);
            }
            _ => {}
        }
    }
    let path = match resolve_source_input(input.as_deref(), target_name.as_deref()) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let output = match compile_file(&path) {
        Ok(output) => output,
        Err(code) => return code,
    };
    if !output.diagnostics.is_empty() {
        emit_compile_diagnostics(&output, &output.diagnostics);
        return ExitCode::from(1);
    }
    match write_api_docs(&output, &output_dir) {
        Ok(()) => {
            println!("{}", output_dir.join("index.md").display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("failed to write documentation: {error}");
            ExitCode::from(1)
        }
    }
}

fn write_api_docs(
    output: &ysa_driver::CompileOutput,
    output_dir: &std::path::Path,
) -> io::Result<()> {
    fs::create_dir_all(output_dir)?;
    let mut modules = output
        .source_ids
        .iter()
        .map(|source_id| (*source_id, output.db.source(*source_id).path))
        .collect::<Vec<_>>();
    modules.sort_by(|left, right| left.1.cmp(&right.1));

    let mut index = String::from("# YSA API\n\nOnly explicitly public declarations are listed.\n");
    for (module_index, (source_id, source_path)) in modules.into_iter().enumerate() {
        let typed = output.db.full_typed_module(source_id);
        let public_decls = typed
            .value
            .module
            .decls
            .iter()
            .filter(|decl| declaration_is_public(decl))
            .collect::<Vec<_>>();
        if public_decls.is_empty() {
            continue;
        }
        let file_name = format!("module-{module_index}.md");
        let _ = write!(index, "\n- [{source_path}]({file_name})");
        let mut page = format!("# `{source_path}`\n\nSource: `{source_path}`\n");
        for decl in public_decls {
            render_api_declaration(&mut page, decl);
        }
        fs::write(output_dir.join(file_name), page)?;
    }
    index.push('\n');
    fs::write(output_dir.join("index.md"), index)
}

fn declaration_is_public(decl: &ysa_sema::Decl) -> bool {
    match decl {
        ysa_sema::Decl::Struct(item) => item.visibility == ysa_sema::Visibility::Public,
        ysa_sema::Decl::Proc(item) => item.visibility == ysa_sema::Visibility::Public,
        ysa_sema::Decl::Protocol(item) => item.visibility == ysa_sema::Visibility::Public,
        ysa_sema::Decl::Const(item) => item.visibility == ysa_sema::Visibility::Public,
    }
}

fn render_api_declaration(page: &mut String, decl: &ysa_sema::Decl) {
    match decl {
        ysa_sema::Decl::Struct(item) => {
            let _ = write!(page, "\n## `{}`\n", item.name);
            render_note(page, item.note.as_ref());
            if matches!(item.kind, ysa_sema::AggregateKind::Opaque) {
                let _ = write!(page, "\n```ysa\npub {} :: opaque\n```\n", item.name);
                return;
            }
            for field in &item.fields {
                let _ = write!(page, "\n- `{}`: `{}`", field.name, field.ty.display());
            }
            page.push('\n');
        }
        ysa_sema::Decl::Proc(item) => {
            let _ = write!(page, "\n## `{}`\n", item.name);
            render_note(page, item.note.as_ref());
            let params = item
                .params
                .iter()
                .map(|param| format!("{}: {}", param.binding.name, param.binding.ty.display()))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(
                page,
                "\n```ysa\npub {} :: proc({params}) {}\n```\n",
                item.name,
                item.return_type.display()
            );
        }
        ysa_sema::Decl::Protocol(item) => {
            let _ = write!(page, "\n## `{}`\n", item.name);
            render_note(page, item.note.as_ref());
            for method in &item.methods {
                let _ = write!(page, "\n- `{}`", method.name);
            }
            page.push('\n');
        }
        ysa_sema::Decl::Const(item) => {
            let _ = write!(page, "\n## `{}`\n", item.name);
            render_note(page, item.note.as_ref());
            let _ = write!(page, "\nType: `{}`\n", item.ty.display());
        }
    }
}

fn render_note(page: &mut String, note: Option<&ysa_syntax::Note>) {
    if let Some(note) = note {
        page.push('\n');
        page.push_str(&note.join("\n"));
        page.push('\n');
    }
}

fn command_build(args: Vec<String>) -> ExitCode {
    let (product, args) = match parse_build_product(args) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let (input, target_name, args) = split_project_selection(args);
    let path = match product {
        BuildProduct::Executable => resolve_source_input(input.as_deref(), target_name.as_deref()),
        BuildProduct::Library(_) if target_name.is_some() => {
            eprintln!("`--bin` cannot be combined with a library output");
            return ExitCode::from(2);
        }
        BuildProduct::Library(_) => resolve_library_source_input(input.as_deref()),
    };
    let path = match path {
        Ok(path) => path,
        Err(code) => return code,
    };
    let options = match parse_build_options(&path, args) {
        Ok(options) => options,
        Err(code) => return code,
    };
    match product {
        BuildProduct::Executable => match build_native_executable(&path, &options) {
            Ok(artifact) => {
                println!("{}", artifact.executable_path.display());
                ExitCode::SUCCESS
            }
            Err(error) => emit_native_build_error(&path, &options, error),
        },
        BuildProduct::Library(kind) => match build_native_library(&path, kind, &options) {
            Ok(artifact) => {
                println!("{}", artifact.output_path.display());
                ExitCode::SUCCESS
            }
            Err(error) => emit_native_build_error(&path, &options, error),
        },
    }
}

#[derive(Clone, Copy)]
enum BuildProduct {
    Executable,
    Library(NativeLibraryKind),
}

fn parse_build_product(args: Vec<String>) -> Result<(BuildProduct, Vec<String>), ExitCode> {
    let mut product = BuildProduct::Executable;
    let mut remaining = Vec::new();
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        if argument == "--emit" {
            let Some(value) = iter.next() else {
                eprintln!("missing value after `--emit`");
                return Err(ExitCode::from(2));
            };
            product = match value.as_str() {
                "executable" => BuildProduct::Executable,
                "object" => BuildProduct::Library(NativeLibraryKind::Object),
                "static" => BuildProduct::Library(NativeLibraryKind::Static),
                "shared" => BuildProduct::Library(NativeLibraryKind::Shared),
                _ => {
                    eprintln!("unknown output kind `{value}`");
                    return Err(ExitCode::from(2));
                }
            };
        } else {
            remaining.push(argument);
        }
    }
    Ok((product, remaining))
}

fn command_fmt(args: Vec<String>) -> ExitCode {
    let mut check = false;
    let mut input = None;
    for arg in args {
        if arg == "--check" {
            check = true;
        } else if arg.starts_with('-') {
            eprintln!("unknown fmt flag `{arg}`");
            return ExitCode::from(2);
        } else if input.replace(arg).is_some() {
            eprintln!("ysa fmt accepts at most one file or project path");
            return ExitCode::from(2);
        }
    }
    let paths = match format_input_paths(input.as_deref()) {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let mut unchanged = true;
    for path in paths {
        if !format_file(&path, check) {
            unchanged = false;
        }
    }
    exit_from_diagnostics(unchanged)
}

fn format_file(path: &std::path::Path, check: bool) -> bool {
    let display_path = path.display();

    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) => {
            eprintln!("failed to read {display_path}: {err}");
            return false;
        }
    };

    let formatted = match format_source(&source) {
        Ok(formatted) => formatted,
        Err(FormatError::Parse(diagnostics)) => {
            emit_diagnostics(
                &ysa_diagnostics::SourceFile::new(display_path.to_string(), &source),
                &diagnostics,
            );
            return false;
        }
    };

    if formatted == source {
        return true;
    }
    if check {
        eprintln!("{} is not formatted", path.display());
        return false;
    }
    if let Err(err) = fs::write(path, formatted) {
        eprintln!("failed to write {display_path}: {err}");
        return false;
    }
    true
}

fn command_run(args: Vec<String>) -> ExitCode {
    let (input, target_name, args) = split_project_selection(args);
    let path = match resolve_source_input(input.as_deref(), target_name.as_deref()) {
        Ok(path) => path,
        Err(code) => return code,
    };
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
                    .map_or_else(|| ExitCode::from(1), ExitCode::from)
            }
        }
        Err(error) => emit_native_build_error(&path, &options, error),
    }
}

fn command_test(args: Vec<String>) -> ExitCode {
    let selection = match parse_test_selection(args) {
        Ok(selection) => selection,
        Err(code) => return code,
    };
    let project = match resolve_project_manifest(std::path::Path::new(
        selection.input.as_deref().unwrap_or("."),
    )) {
        Ok(project) => project,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };
    if let Err(error) = write_project_lockfile(&project) {
        eprintln!("{error}");
        return ExitCode::from(1);
    }
    let Ok(tests) = discover_project_tests(&project, selection.filter.as_deref()) else {
        return ExitCode::from(1);
    };
    let mut failed = 0_usize;
    for (index, test) in tests.iter().enumerate() {
        let path = test.path.to_string_lossy();
        let (mut options, program_args) =
            match parse_native_options(&path, selection.native_args.clone(), false) {
                Ok(parsed) => parsed,
                Err(code) => return code,
            };
        if !program_args.is_empty() {
            eprintln!("program arguments are not supported by `ysa test`");
            return ExitCode::from(2);
        }
        let output_name = test
            .path
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or("test");
        options.output_path = Some(
            project
                .manifest_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .join("out/tests")
                .join(format!("{index:04}-{output_name}")),
        );
        let build = build_native_executable_from_source(&path, &test.source, &options);
        match build {
            Ok(artifact) => match Command::new(&artifact.execution_plan.program)
                .args(&artifact.execution_plan.args)
                .status()
            {
                Ok(status) if status.success() => println!("ok     {}", test.display_name),
                Ok(status) => {
                    failed += 1;
                    eprintln!(
                        "FAILED {} at {}:{}:{} (exit {})",
                        test.display_name,
                        test.path.display(),
                        test.failure_location.line,
                        test.failure_location.column,
                        status
                            .code()
                            .map_or_else(|| "signal".to_string(), |code| code.to_string())
                    );
                }
                Err(error) => {
                    failed += 1;
                    eprintln!(
                        "FAILED {} at {}:{}:{}: {error}",
                        test.display_name,
                        test.path.display(),
                        test.failure_location.line,
                        test.failure_location.column,
                    );
                }
            },
            Err(error) => {
                failed += 1;
                emit_test_build_error(test, &path, &options, error);
                eprintln!("FAILED {} (compile)", test.display_name);
            }
        }
    }
    println!("{} passed; {failed} failed", tests.len() - failed);
    exit_from_diagnostics(failed == 0)
}

struct DiscoveredTest {
    path: PathBuf,
    display_name: String,
    source: String,
    failure_location: ysa_diagnostics::SourceLocation,
}

#[derive(Clone, Copy)]
struct TestSourceSpan {
    span: ysa_diagnostics::Span,
    body_span: ysa_diagnostics::Span,
}

fn discover_project_tests(
    project: &ysa_driver::ProjectManifest,
    filter: Option<&str>,
) -> Result<Vec<DiscoveredTest>, ()> {
    let mut paths = Vec::new();
    for root in [&project.source_root, &project.test_root] {
        if root.is_dir()
            && let Err(error) = collect_ysa_files(root, &mut paths)
        {
            eprintln!("failed to enumerate {}: {error}", root.display());
            return Err(());
        }
    }
    paths.sort();
    paths.dedup();

    let package_root = project
        .manifest_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut names = BTreeMap::<String, (PathBuf, ysa_diagnostics::Span)>::new();
    let mut tests = Vec::new();
    for path in paths {
        let source = match fs::read_to_string(&path) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("failed to read {}: {error}", path.display());
                return Err(());
            }
        };
        let parsed = parse(&source);
        if !parsed.diagnostics.is_empty() {
            let source_file = ysa_diagnostics::SourceFile::new(path.to_string_lossy(), source);
            emit_diagnostics(&source_file, &parsed.diagnostics);
            return Err(());
        }
        let declarations = parsed
            .module
            .items
            .iter()
            .filter_map(|item| match item {
                ItemSyntax::Test(test) => Some(test),
                _ => None,
            })
            .collect::<Vec<_>>();
        let relative_path = path
            .strip_prefix(package_root)
            .unwrap_or(&path)
            .to_string_lossy();
        let spans = declarations
            .iter()
            .map(|test| TestSourceSpan {
                span: test.span,
                body_span: test.body_span,
            })
            .collect::<Vec<_>>();
        for (selected, test) in declarations.iter().enumerate() {
            if let Some((first_path, first_span)) =
                names.insert(test.display_name.clone(), (path.clone(), test.name_span))
            {
                report_duplicate_test(project, &path, &source, test, &first_path, first_span);
                return Err(());
            }
            if filter.is_none_or(|filter| {
                test.display_name.contains(filter) || relative_path.contains(filter)
            }) {
                tests.push(DiscoveredTest {
                    path: path.clone(),
                    display_name: test.display_name.clone(),
                    source: test_source_overlay(&source, &spans, selected),
                    failure_location: test_failure_location(&path, &source, test),
                });
            }
        }
    }
    tests.sort_by(|left, right| {
        left.display_name
            .cmp(&right.display_name)
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok(tests)
}

fn report_duplicate_test(
    project: &ysa_driver::ProjectManifest,
    path: &std::path::Path,
    source: &str,
    test: &TestSyntax,
    first_path: &std::path::Path,
    first_span: ysa_diagnostics::Span,
) {
    let message = format!(
        "duplicate test name `{}`; test display names must be unique within package `{}`",
        test.display_name, project.package_name
    );
    let current_file = ysa_diagnostics::SourceFile::new(path.to_string_lossy(), source);
    emit_diagnostics(
        &current_file,
        &[Diagnostic::parse_error(message, Some(test.name_span))],
    );
    if let Ok(first_source) = fs::read_to_string(first_path) {
        let first_file =
            ysa_diagnostics::SourceFile::new(first_path.to_string_lossy(), first_source);
        emit_diagnostics(
            &first_file,
            &[Diagnostic::parse_error(
                format!("first declaration of test `{}` is here", test.display_name),
                Some(first_span),
            )],
        );
    }
}

fn test_failure_location(
    path: &std::path::Path,
    source: &str,
    test: &TestSyntax,
) -> ysa_diagnostics::SourceLocation {
    let test_source = &source[test.span.start..test.span.end];
    let mut assertions = test_source.match_indices(".assert(");
    let first = assertions
        .next()
        .map(|(offset, _)| test.span.start + offset + 1);
    let offset = if first.is_some() && assertions.next().is_none() {
        first.unwrap_or(test.name_span.start)
    } else {
        test.name_span.start
    };
    ysa_diagnostics::SourceFile::new(path.to_string_lossy(), source).line_col(offset)
}

fn test_source_overlay(source: &str, tests: &[TestSourceSpan], selected: usize) -> String {
    let mut output = source.to_string();
    for (index, test) in tests.iter().enumerate().rev() {
        if index == selected {
            output.replace_range(test.span.start..test.body_span.start, "main :: proc() ");
        } else {
            let replacement = source[test.span.start..test.span.end]
                .chars()
                .map(|character| if character == '\n' { '\n' } else { ' ' })
                .collect::<String>();
            output.replace_range(test.span.start..test.span.end, &replacement);
        }
    }
    output
}

struct TestSelection {
    input: Option<String>,
    filter: Option<String>,
    native_args: Vec<String>,
}

fn parse_test_selection(args: Vec<String>) -> Result<TestSelection, ExitCode> {
    let mut iter = args.into_iter().peekable();
    let input = iter.next_if(|argument| !argument.starts_with('-'));
    let mut filter = None;
    let mut native_args = Vec::new();
    while let Some(argument) = iter.next() {
        if argument == "--filter" {
            let Some(value) = iter.next() else {
                eprintln!("missing value after `--filter`");
                return Err(ExitCode::from(2));
            };
            filter = Some(value);
        } else {
            native_args.push(argument);
        }
    }
    Ok(TestSelection {
        input,
        filter,
        native_args,
    })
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

fn command_dump(path: Option<String>, mode: &DumpMode) -> ExitCode {
    let Some(path) = path else {
        print_usage();
        return ExitCode::from(2);
    };
    let output = match compile_file(&path) {
        Ok(output) => output,
        Err(code) => return code,
    };
    emit_compile_diagnostics(&output, &output.diagnostics);

    match mode {
        DumpMode::Syntax => println!("{:#?}", output.syntax),
        DumpMode::Typed => println!("{:#?}", output.typed),
        DumpMode::Mir => println!("{:#?}", output.mir),
    }
    exit_from_diagnostics(output.diagnostics.is_empty())
}

fn compile_file(path: &str) -> Result<ysa_driver::CompileOutput, ExitCode> {
    let target = match host_target() {
        Ok(target) => target,
        Err(error) => {
            eprintln!("failed to select the host target: {error}");
            return Err(ExitCode::from(1));
        }
    };
    match compile_path_for_target(path, target) {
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

fn emit_compile_diagnostics(output: &ysa_driver::CompileOutput, diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        let source = diagnostic
            .source_path
            .as_deref()
            .and_then(|path| output.db.source_id_for_path(path))
            .map_or_else(
                || output.source.clone(),
                |source_id| output.db.source(source_id),
            );
        eprintln!("{}", diagnostic.render(&source));
    }
}

fn print_repl_result(path: &str, source: String) {
    let output = match compile_text(path, source) {
        Ok(output) => output,
        Err(error) => {
            eprintln!("failed to initialize compiler sources: {error}");
            return;
        }
    };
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
    eprintln!("  ysa init [directory]");
    eprintln!("  ysa check [file.ysa|project] [--bin <name>]");
    eprintln!("  ysa build [file.ysa|project] [--bin <name>]");
    eprintln!("  ysa fmt [file.ysa|project] [--check]");
    eprintln!("  ysa run [file.ysa|project] [--bin <name>]");
    eprintln!("  ysa test [project] [--filter <substring>]");
    eprintln!("  ysa doc [file.ysa|project] [--bin <name>] [-o <directory>]");
    eprintln!(
        "    flags: [--target <triple>] [--backend <name>] [--profile <name>|--release] [--nolibc] [--dynamic-linker <target-path>] [--soname <name>] [--runner <cmd...>] [-o <path>]"
    );
    eprintln!("    build outputs: [--emit <executable|object|static|shared>]");
    eprintln!(
        "    project config: nearest ysa.toml, with build defaults and target sections overridden by CLI flags"
    );
    eprintln!("  ysa repl [-l file.ysa]");
    eprintln!("  ysa lsp");
    eprintln!("  ysa dump-syntax <file.ysa>");
    eprintln!("  ysa dump-typed <file.ysa>");
    eprintln!("  ysa dump-mir <file.ysa>");
}

fn split_project_selection(args: Vec<String>) -> (Option<String>, Option<String>, Vec<String>) {
    let mut iter = args.into_iter().peekable();
    let input = iter.next_if(|argument| !argument.starts_with('-'));
    let mut target_name = None;
    let mut remaining = Vec::new();
    while let Some(arg) = iter.next() {
        if arg == "--bin" {
            if let Some(name) = iter.next() {
                target_name = Some(name);
            } else {
                remaining.push(arg);
            }
        } else {
            remaining.push(arg);
        }
    }
    (input, target_name, remaining)
}

fn resolve_source_input(
    input: Option<&str>,
    target_name: Option<&str>,
) -> Result<String, ExitCode> {
    let input = input.unwrap_or(".");
    let input_path = std::path::Path::new(input);
    if input_path
        .extension()
        .is_some_and(|extension| extension == "ysa")
    {
        if target_name.is_some() {
            eprintln!("`--bin` can only be used with a project");
            return Err(ExitCode::from(2));
        }
        return Ok(input.to_string());
    }
    let project = resolve_project_manifest(input_path).map_err(|error| {
        eprintln!("{error}");
        ExitCode::from(1)
    })?;
    write_project_lockfile(&project).map_err(|error| {
        eprintln!("{error}");
        ExitCode::from(1)
    })?;
    let target = match target_name {
        Some(name) => project
            .executables
            .iter()
            .find(|target| target.name == name),
        None if project.executables.len() == 1 => project.executables.first(),
        None => {
            eprintln!(
                "project `{}` has multiple executable targets; select one with `--bin <name>`",
                project.package_name
            );
            return Err(ExitCode::from(2));
        }
    };
    let Some(target) = target else {
        eprintln!(
            "project `{}` has no executable target matching `{}`",
            project.package_name,
            target_name.unwrap_or("")
        );
        return Err(ExitCode::from(2));
    };
    if !target.path.is_file() {
        eprintln!(
            "executable target `{}` does not exist at {}",
            target.name,
            target.path.display()
        );
        return Err(ExitCode::from(1));
    }
    Ok(target.path.to_string_lossy().into_owned())
}

fn resolve_library_source_input(input: Option<&str>) -> Result<String, ExitCode> {
    let input = input.unwrap_or(".");
    let input_path = std::path::Path::new(input);
    if input_path
        .extension()
        .is_some_and(|extension| extension == "ysa")
    {
        return Ok(input.to_string());
    }
    let project = resolve_project_manifest(input_path).map_err(|error| {
        eprintln!("{error}");
        ExitCode::from(1)
    })?;
    write_project_lockfile(&project).map_err(|error| {
        eprintln!("{error}");
        ExitCode::from(1)
    })?;
    let Some(library) = project.library else {
        eprintln!(
            "project `{}` has no [library] target for the requested output",
            project.package_name
        );
        return Err(ExitCode::from(2));
    };
    if !library.path.is_file() {
        eprintln!(
            "library target does not exist at {}",
            library.path.display()
        );
        return Err(ExitCode::from(1));
    }
    Ok(library.path.to_string_lossy().into_owned())
}

fn format_input_paths(input: Option<&str>) -> Result<Vec<PathBuf>, ExitCode> {
    let input = input.unwrap_or(".");
    let path = std::path::Path::new(input);
    if path.extension().is_some_and(|extension| extension == "ysa") {
        return Ok(vec![path.to_path_buf()]);
    }
    let project = resolve_project_manifest(path).map_err(|error| {
        eprintln!("{error}");
        ExitCode::from(1)
    })?;
    let mut paths = Vec::new();
    collect_ysa_files(&project.source_root, &mut paths).map_err(|error| {
        eprintln!(
            "failed to enumerate {}: {error}",
            project.source_root.display()
        );
        ExitCode::from(1)
    })?;
    paths.sort();
    Ok(paths)
}

fn collect_ysa_files(directory: &std::path::Path, paths: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_ysa_files(&path, paths)?;
        } else if path.extension().is_some_and(|extension| extension == "ysa") {
            paths.push(path);
        }
    }
    Ok(())
}

fn command_init(path: Option<String>) -> ExitCode {
    let root = PathBuf::from(path.unwrap_or_else(|| ".".to_string()));
    let manifest_path = root.join("ysa.toml");
    let source_path = root.join("src/main.ysa");
    if manifest_path.exists() || source_path.exists() {
        eprintln!(
            "refusing to overwrite an existing ysa.toml or src/main.ysa in {}",
            root.display()
        );
        return ExitCode::from(1);
    }
    let package_name = root
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| {
            name.chars()
                .next()
                .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
                && name
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || character == '_')
        })
        .unwrap_or("app");
    if let Err(error) = fs::create_dir_all(root.join("src")) {
        eprintln!("failed to create {}: {error}", root.display());
        return ExitCode::from(1);
    }
    let manifest = format!("[package]\nname = \"{package_name}\"\nsource = \"src\"\n");
    if let Err(error) = fs::write(&manifest_path, manifest) {
        eprintln!("failed to write {}: {error}", manifest_path.display());
        return ExitCode::from(1);
    }
    if let Err(error) = fs::write(&source_path, "main :: proc() i32 {\n    return 0\n}\n") {
        eprintln!("failed to write {}: {error}", source_path.display());
        return ExitCode::from(1);
    }
    println!("created project `{package_name}` in {}", root.display());
    ExitCode::SUCCESS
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

fn next_option_value(
    iter: &mut impl Iterator<Item = String>,
    flag: &str,
) -> Result<String, ExitCode> {
    let Some(value) = iter.next() else {
        eprintln!("missing value after `{flag}`");
        return Err(ExitCode::from(2));
    };
    Ok(value)
}

fn parse_option_value<T>(
    iter: &mut impl Iterator<Item = String>,
    flag: &str,
    kind: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<T, ExitCode> {
    let value = next_option_value(iter, flag)?;
    let Some(parsed) = parse(&value) else {
        eprintln!("unknown {kind} `{value}`");
        return Err(ExitCode::from(2));
    };
    Ok(parsed)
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
    let mut link_mode = LinkMode::default();
    let mut output_path = None;
    let mut toolchain = NativeToolchainOptions::default();
    let mut link = NativeLinkOptions::default();
    let mut program_args = Vec::new();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--target" => {
                target = parse_option_value(&mut iter, "--target", "target", parse_target_name)?;
            }
            "--backend" => {
                backend =
                    parse_option_value(&mut iter, "--backend", "backend", parse_backend_name)?;
            }
            "--profile" => {
                profile =
                    parse_option_value(&mut iter, "--profile", "profile", parse_profile_name)?;
            }
            "--release" => {
                profile = BuildProfile::Release;
            }
            "--nolibc" => {
                link_mode = LinkMode::Kernel;
            }
            "--dynamic-linker" => {
                link.dynamic_linker = Some(PathBuf::from(next_option_value(
                    &mut iter,
                    "--dynamic-linker",
                )?));
            }
            "--soname" if allow_output => {
                link.soname = Some(next_option_value(&mut iter, "--soname")?);
            }
            "-o" | "--output" if allow_output => {
                let value = next_option_value(&mut iter, &arg)?;
                output_path = Some(PathBuf::from(value));
            }
            "--runner" => {
                let value = next_option_value(&mut iter, "--runner")?;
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
            "--soname" => {
                eprintln!("`--soname` is only supported for `ysa build`");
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
            link_mode,
            output_path,
            backend,
            profile,
            llvm: NativeLlvmOptions::default(),
            toolchain,
            link,
        },
        program_args,
    ))
}

fn emit_native_build_error(
    path: &str,
    options: &NativeBuildOptions,
    error: NativeBuildError,
) -> ExitCode {
    match error {
        NativeBuildError::Io(error) => {
            eprintln!("failed to build {path}: {error}");
        }
        NativeBuildError::Diagnostics(diagnostics) => {
            match compile_path_for_target(path, options.target) {
                Ok(output) => emit_compile_diagnostics(&output, &diagnostics),
                Err(error) => eprintln!("failed to render diagnostics for {path}: {error}"),
            }
        }
        NativeBuildError::Backend {
            error,
            source_path,
            span,
            llvm_ir_path,
            llvm_ir_write_error,
        } => {
            if let Some(span) = span {
                let message = match &error {
                    ysa_backend_llvm::BackendError::Unsupported(message)
                    | ysa_backend_llvm::BackendError::InvalidMir(message)
                    | ysa_backend_llvm::BackendError::Llvm(message) => message.clone(),
                    ysa_backend_llvm::BackendError::Located { error, .. } => match &**error {
                        ysa_backend_llvm::BackendError::Unsupported(message)
                        | ysa_backend_llvm::BackendError::InvalidMir(message)
                        | ysa_backend_llvm::BackendError::Llvm(message) => message.clone(),
                        ysa_backend_llvm::BackendError::Located { .. } => {
                            format!("{error:?}")
                        }
                    },
                };
                let mut diagnostic = Diagnostic::invalid_mir(message, Some(span));
                diagnostic.source_path = source_path;
                match compile_path_for_target(path, options.target) {
                    Ok(output) => emit_compile_diagnostics(&output, &[diagnostic]),
                    Err(render_error) => {
                        eprintln!("backend error: {error:?}");
                        eprintln!("failed to render backend location: {render_error}");
                    }
                }
            } else if let Some(source_path) = source_path {
                eprintln!("{source_path}: backend error: {error:?}");
            } else {
                eprintln!("backend error: {error:?}");
            }
            if let Some(path) = llvm_ir_path {
                eprintln!("saved LLVM IR to {}", path.display());
            }
            if let Some(error) = llvm_ir_write_error {
                eprintln!("failed to preserve LLVM IR for the backend error: {error}");
            }
        }
        NativeBuildError::Config(message) | NativeBuildError::Unsupported(message) => {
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

fn emit_test_build_error(
    test: &DiscoveredTest,
    path: &str,
    options: &NativeBuildOptions,
    error: NativeBuildError,
) {
    let NativeBuildError::Diagnostics(diagnostics) = &error else {
        let _ = emit_native_build_error(path, options, error);
        return;
    };
    for diagnostic in diagnostics {
        let diagnostic_path = diagnostic.source_path.as_deref().unwrap_or(path);
        let source = if diagnostic_path == path {
            test.source.clone()
        } else {
            match fs::read_to_string(diagnostic_path) {
                Ok(source) => source,
                Err(read_error) => {
                    eprintln!("{}: {}", diagnostic_path, diagnostic.message);
                    eprintln!("failed to load diagnostic source: {read_error}");
                    continue;
                }
            }
        };
        let source_file = ysa_diagnostics::SourceFile::new(diagnostic_path, source);
        eprintln!("{}", diagnostic.render(&source_file));
    }
}

enum DumpMode {
    Syntax,
    Typed,
    Mir,
}

#[cfg(test)]
mod tests {
    use super::{TestSourceSpan, parse_native_options, test_source_overlay, write_api_docs};
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    use ysa_driver::LinkMode;
    use ysa_driver::compile_text;
    use ysa_syntax::{ItemSyntax, parse};

    #[test]
    fn declaration_test_overlay_selects_exactly_one_non_callable_body() {
        let source = r#"
            helper :: proc() bool { return true }
            test "first" { helper() }
            test "second" { helper() }
        "#;
        let parsed = parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let spans = parsed
            .module
            .items
            .iter()
            .filter_map(|item| match item {
                ItemSyntax::Test(test) => Some(TestSourceSpan {
                    span: test.span,
                    body_span: test.body_span,
                }),
                _ => None,
            })
            .collect::<Vec<_>>();
        let overlay = test_source_overlay(source, &spans, 1);
        let reparsed = parse(&overlay);
        assert!(
            reparsed.diagnostics.is_empty(),
            "{:?}",
            reparsed.diagnostics
        );
        assert_eq!(
            reparsed
                .module
                .items
                .iter()
                .filter(|item| matches!(item, ItemSyntax::Proc(proc) if proc.name == "main"))
                .count(),
            1
        );
        assert!(
            !reparsed
                .module
                .items
                .iter()
                .any(|item| matches!(item, ItemSyntax::Test(_)))
        );
    }

    #[test]
    fn api_docs_include_only_public_declarations() -> Result<(), Box<dyn std::error::Error>> {
        let output = compile_text(
            "src/lib.ysa",
            "pub visible :: proc(value: i32) i32 { return value }\nhidden :: proc() i32 { return 0 }",
        )?;
        assert!(output.diagnostics.is_empty(), "{:?}", output.diagnostics);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let output_dir =
            std::env::temp_dir().join(format!("ysa-api-doc-test-{}-{nonce}", std::process::id()));
        write_api_docs(&output, &output_dir)?;
        let mut pages = String::new();
        for entry in fs::read_dir(&output_dir)? {
            let entry = entry?;
            if entry.file_name() != "index.md" {
                pages.push_str(&fs::read_to_string(entry.path())?);
            }
        }
        assert!(pages.contains("`visible`"), "{pages}");
        assert!(!pages.contains("`hidden`"), "{pages}");
        fs::remove_dir_all(output_dir)?;
        Ok(())
    }

    #[test]
    fn native_options_parse_typed_linker_metadata() -> Result<(), Box<dyn std::error::Error>> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let source_path = std::env::temp_dir().join(format!(
            "ysa-cli-link-options-{}-{nonce}.ysa",
            std::process::id()
        ));
        fs::write(&source_path, "main :: proc() i32 { return 0 }")?;
        let parsed = parse_native_options(
            source_path.to_str().ok_or("temporary path is not UTF-8")?,
            vec![
                "--nolibc".to_string(),
                "--dynamic-linker".to_string(),
                "/target/loader.so".to_string(),
                "--soname".to_string(),
                "libysa.so.1".to_string(),
            ],
            true,
        );
        fs::remove_file(source_path)?;
        let Ok((options, arguments)) = parsed else {
            return Err("native linker options did not parse".into());
        };
        assert_eq!(options.link_mode, LinkMode::Kernel);
        assert_eq!(
            options.link.dynamic_linker.as_deref(),
            Some(std::path::Path::new("/target/loader.so"))
        );
        assert_eq!(options.link.soname.as_deref(), Some("libysa.so.1"));
        assert!(arguments.is_empty());
        Ok(())
    }
}
