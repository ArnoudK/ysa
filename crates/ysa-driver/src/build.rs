use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

use ysa_backend_llvm::{
    CodegenOptions, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel, Target, TargetArch,
    TargetOs, emit_object,
};
use ysa_db::Database;
use ysa_mir::{MirModule, Rvalue, Statement};
use ysa_syntax::{ExprSyntax, ItemSyntax};

use crate::{
    config::{
        load_project_config_for_input, merge_llvm_options, merge_toolchain_options,
        resolve_llvm_target_options, target_config_key,
    },
    entry::{build_entry_shim, validate_native_entry},
    source::{load_source_graph, normalize_path},
    types::{
        AARCH64_SYSROOT_ENV, BackendKind, BuildProfile, CompileOutput, NativeBuildArtifact,
        NativeBuildDefaults, NativeBuildError, NativeBuildOptions, NativeRunner, NativeToolchain,
        NativeToolchainOptions,
    },
};

pub fn compile_text(path: impl Into<String>, text: impl Into<String>) -> CompileOutput {
    let (db, source_id) = Database::from_source(path, text);
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mir = db.mir(source_id).value;
    let diagnostics = db.diagnostics(source_id);

    CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        diagnostics,
    }
}

pub fn compile_path(path: impl Into<String>) -> Result<CompileOutput, std::io::Error> {
    let path = path.into();
    let root_path = normalize_path(Path::new(&path));
    let mut db = Database::new();
    let mut visited = HashSet::new();
    let source_id = load_source_graph(&mut db, &root_path, &mut visited)?;
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mir = db.mir(source_id).value;
    let diagnostics = source_ids
        .iter()
        .flat_map(|source_id| db.diagnostics(*source_id))
        .collect();

    Ok(CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        diagnostics,
    })
}

pub fn build_defaults_for_input(input_path: &str) -> Result<NativeBuildDefaults, NativeBuildError> {
    let project_config = load_project_config_for_input(input_path)?;
    let build = project_config
        .as_ref()
        .map(|config| &config.build)
        .cloned()
        .unwrap_or_default();
    let target = match build.default_target.as_deref() {
        Some(value) => parse_target_name(value).ok_or_else(|| {
            NativeBuildError::Config(format!("unknown build.default_target `{value}`"))
        })?,
        None => host_target()?,
    };
    let backend = match build.backend.as_deref() {
        Some(value) => parse_backend_name(value)
            .ok_or_else(|| NativeBuildError::Config(format!("unknown build.backend `{value}`")))?,
        None => BackendKind::Llvm,
    };
    let profile = match build.profile.as_deref() {
        Some(value) => parse_profile_name(value)
            .ok_or_else(|| NativeBuildError::Config(format!("unknown build.profile `{value}`")))?,
        None => BuildProfile::Dev,
    };

    Ok(NativeBuildDefaults {
        target,
        backend,
        profile,
    })
}

pub fn build_native_executable(
    input_path: &str,
    options: &NativeBuildOptions,
) -> Result<NativeBuildArtifact, NativeBuildError> {
    let project_config = load_project_config_for_input(input_path)?;
    let project_target = project_config
        .as_ref()
        .and_then(|config| config.targets.get(target_config_key(options.target)));
    if let Some(project_backend) = project_target.and_then(|config| config.backend.as_deref()) {
        let configured = parse_backend_name(project_backend).ok_or_else(|| {
            NativeBuildError::Config(format!(
                "unknown backend `{project_backend}` for target `{}`",
                target_config_key(options.target)
            ))
        })?;
        if configured != options.backend {
            return Err(NativeBuildError::Unsupported(format!(
                "target `{}` is configured for backend `{project_backend}`, but build requested `{:?}`",
                target_config_key(options.target),
                options.backend
            )));
        }
    }
    let merged_toolchain = merge_toolchain_options(project_target, &options.toolchain);
    let merged_llvm = merge_llvm_options(project_target, &options.llvm)?;
    let toolchain = resolve_toolchain(options.target, &merged_toolchain)?;
    let output = compile_path(input_path)?;
    if !output.diagnostics.is_empty() {
        return Err(NativeBuildError::Diagnostics(output.diagnostics));
    }

    validate_native_entry(&output.mir)?;
    let system_libraries = collect_system_libraries(&output.db, &output.source_ids, options.target)?;

    let executable_path = options
        .output_path
        .clone()
        .unwrap_or_else(|| default_output_path(input_path, options.target));
    let object_path = executable_path.with_extension(options.target.object_extension());
    if let Some(parent) = object_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let shim_source = build_entry_shim(
        output
            .mir
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("validated native entry must have main"),
    )?;
    let temp_dir = unique_temp_dir("ysa-native");
    fs::create_dir_all(&temp_dir)?;
    let shim_path = temp_dir.join("entry.c");
    fs::write(&shim_path, shim_source)?;
    let alloc_runtime_archive = if output
        .source_ids
        .iter()
        .any(|source_id| module_uses_alloc_runtime(&output.db.mir(*source_id).value))
    {
        Some(build_alloc_runtime_staticlib(options.target, options.profile)?)
    } else {
        None
    };
    let mut object_paths = Vec::with_capacity(output.source_ids.len());
    for source_id in &output.source_ids {
        let mir = output.db.mir(*source_id).value;
        let source_path = output.db.source(*source_id).path.clone();
        let object_output_path = if *source_id == output.source_id {
            object_path.clone()
        } else {
            temp_dir
                .join(
                    Path::new(&source_path)
                        .file_stem()
                        .and_then(|name| name.to_str())
                        .unwrap_or("module"),
                )
                .with_extension(options.target.object_extension())
        };
        let object = match options.backend {
            BackendKind::Llvm => emit_object(
                &mir,
                &CodegenOptions {
                    target: options.target,
                    emit_ir: false,
                    optimize: matches!(options.profile, BuildProfile::Release),
                    llvm: resolve_llvm_target_options(&merged_llvm),
                },
            )
            .map_err(|failure| persist_backend_failure(failure, &object_output_path))?,
        };
        fs::write(&object_output_path, object)?;
        object_paths.push(object_output_path);
    }

    link_native_executable(
        &toolchain,
        &object_paths,
        alloc_runtime_archive.as_deref(),
        &system_libraries,
        &shim_path,
        &executable_path,
    )?;

    Ok(NativeBuildArtifact {
        execution_plan: build_execution_plan(&toolchain, &executable_path),
        executable_path,
        object_path,
    })
}

pub(crate) fn persist_backend_failure(
    failure: ysa_backend_llvm::BackendFailure,
    executable_path: &Path,
) -> NativeBuildError {
    let llvm_ir_path = match failure.llvm_ir {
        Some(llvm_ir) => {
            let path = executable_path.with_extension("ll");
            match fs::write(&path, llvm_ir) {
                Ok(()) => Some(path),
                Err(_) => None,
            }
        }
        None => None,
    };
    NativeBuildError::Backend {
        error: failure.error,
        llvm_ir_path,
    }
}

pub fn host_target() -> Result<Target, NativeBuildError> {
    host_target_for(std::env::consts::ARCH, std::env::consts::OS)
}

pub fn parse_target_name(value: &str) -> Option<Target> {
    match value {
        "x86_64-linux" => Some(Target::LINUX_X86_64),
        "aarch64-linux" => Some(Target::LINUX_AARCH64),
        _ => None,
    }
}

pub fn parse_backend_name(value: &str) -> Option<BackendKind> {
    match value {
        "llvm" => Some(BackendKind::Llvm),
        _ => None,
    }
}

pub fn parse_profile_name(value: &str) -> Option<BuildProfile> {
    match value {
        "dev" => Some(BuildProfile::Dev),
        "release" => Some(BuildProfile::Release),
        _ => None,
    }
}

pub(crate) fn parse_llvm_relocation_model_name(value: &str) -> Option<LlvmRelocationModel> {
    match value {
        "default" => Some(LlvmRelocationModel::Default),
        "static" => Some(LlvmRelocationModel::Static),
        "pic" => Some(LlvmRelocationModel::Pic),
        "dynamic-no-pic" => Some(LlvmRelocationModel::DynamicNoPic),
        _ => None,
    }
}

pub(crate) fn parse_llvm_code_model_name(value: &str) -> Option<LlvmCodeModel> {
    match value {
        "default" => Some(LlvmCodeModel::Default),
        "small" => Some(LlvmCodeModel::Small),
        "kernel" => Some(LlvmCodeModel::Kernel),
        "medium" => Some(LlvmCodeModel::Medium),
        "large" => Some(LlvmCodeModel::Large),
        _ => None,
    }
}

pub(crate) fn host_target_for(arch: &str, os: &str) -> Result<Target, NativeBuildError> {
    if os != "linux" {
        return Err(NativeBuildError::Unsupported(format!(
            "host OS `{os}` is not supported yet; only Linux hosts can infer a native target"
        )));
    }
    match arch {
        "x86_64" => Ok(Target::LINUX_X86_64),
        "aarch64" => Ok(Target::LINUX_AARCH64),
        other => Err(NativeBuildError::Unsupported(format!(
            "host architecture `{other}` is not supported yet"
        ))),
    }
}

pub(crate) fn resolve_toolchain(
    target: Target,
    options: &NativeToolchainOptions,
) -> Result<NativeToolchain, NativeBuildError> {
    let linker = options
        .linker
        .clone()
        .unwrap_or_else(|| default_linker_for_target(target));
    let configured_sysroot = options
        .sysroot
        .clone()
        .or_else(|| default_sysroot_from_env(target));
    let sysroot = match configured_sysroot {
        Some(sysroot) => {
            if !sysroot.is_dir() {
                return Err(NativeBuildError::Unsupported(format!(
                    "toolchain sysroot must point at an existing directory, got `{}`",
                    sysroot.display()
                )));
            }
            Some(sysroot)
        }
        None => None,
    };
    let runner = resolve_runner(target, sysroot.as_deref(), options.runner.clone())?;

    Ok(NativeToolchain {
        target,
        linker,
        sysroot,
        runner,
        link_args: options.link_args.clone(),
    })
}

fn default_linker_for_target(target: Target) -> PathBuf {
    match target {
        Target {
            arch: TargetArch::Aarch64,
            os: TargetOs::Linux,
        } => PathBuf::from("aarch64-linux-gnu-gcc"),
        _ => PathBuf::from("clang"),
    }
}

fn default_sysroot_from_env(target: Target) -> Option<PathBuf> {
    match target {
        Target {
            arch: TargetArch::Aarch64,
            os: TargetOs::Linux,
        } => std::env::var_os(AARCH64_SYSROOT_ENV).map(PathBuf::from),
        _ => None,
    }
}

fn resolve_runner(
    target: Target,
    sysroot: Option<&Path>,
    override_runner: Option<Vec<String>>,
) -> Result<NativeRunner, NativeBuildError> {
    if let Some(runner) = override_runner {
        let mut parts = runner.into_iter();
        let Some(program) = parts.next() else {
            return Err(NativeBuildError::Unsupported(
                "toolchain runner cannot be empty".to_string(),
            ));
        };
        return Ok(NativeRunner::Command {
            program,
            args: parts.collect(),
        });
    }

    if target == host_target()? {
        return Ok(NativeRunner::Direct);
    }

    match target {
        Target {
            arch: TargetArch::Aarch64,
            os: TargetOs::Linux,
        } => {
            let Some(sysroot) = sysroot else {
                return Err(NativeBuildError::Unsupported(format!(
                    "toolchain for `{}` requires a sysroot; pass `--sysroot <path>` or set {AARCH64_SYSROOT_ENV}",
                    target.llvm_triple()
                )));
            };
            Ok(NativeRunner::Command {
                program: "qemu-aarch64".to_string(),
                args: vec!["-L".to_string(), sysroot.to_string_lossy().into_owned()],
            })
        }
        _ => Err(NativeBuildError::Unsupported(format!(
            "native toolchain for `{}` is not supported yet",
            target.llvm_triple()
        ))),
    }
}

fn build_execution_plan(toolchain: &NativeToolchain, executable_path: &Path) -> ExecutionPlan {
    match &toolchain.runner {
        NativeRunner::Direct => {
            ExecutionPlan::for_binary(toolchain.target, executable_path.to_string_lossy())
        }
        NativeRunner::Command { program, args } => {
            let mut full_args = args.clone();
            full_args.push(executable_path.to_string_lossy().into_owned());
            ExecutionPlan {
                program: program.clone(),
                args: full_args,
            }
        }
    }
}

fn link_native_executable(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    gc_runtime_archive: Option<&Path>,
    system_libraries: &[String],
    shim_path: &Path,
    executable_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = Command::new(&toolchain.linker);
    if linker_accepts_clang_target_flag(&toolchain.linker) {
        command.arg(format!("--target={}", toolchain.target.llvm_triple()));
    }
    if let Some(sysroot) = toolchain.sysroot.as_deref() {
        command.arg(format!("--sysroot={}", sysroot.display()));
    }
    command.args(&toolchain.link_args);
    command.arg(shim_path);
    command.args(object_paths);
    if let Some(gc_runtime_archive) = gc_runtime_archive {
        command.arg(gc_runtime_archive);
    }
    for library in system_libraries {
        command.arg(format!("-l{library}"));
    }
    command.arg("-o");
    command.arg(executable_path);

    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }

    Err(NativeBuildError::LinkFailed {
        command: format!(
            "{}{}{}{} {} {}{}{} -o {}",
            toolchain.linker.display(),
            if linker_accepts_clang_target_flag(&toolchain.linker) {
                format!(" --target={}", toolchain.target.llvm_triple())
            } else {
                String::new()
            },
            toolchain
                .sysroot
                .as_deref()
                .map(|path| format!(" --sysroot={}", path.display()))
                .unwrap_or_default(),
            if toolchain.link_args.is_empty() {
                String::new()
            } else {
                format!(" {}", toolchain.link_args.join(" "))
            },
            shim_path.display(),
            object_paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(" "),
            gc_runtime_archive
                .map(|path| format!(" {}", path.display()))
                .unwrap_or_default(),
            if system_libraries.is_empty() {
                String::new()
            } else {
                format!(
                    " {}",
                    system_libraries
                        .iter()
                        .map(|library| format!("-l{library}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            },
            executable_path.display()
        ),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn collect_system_libraries(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
    target: Target,
) -> Result<Vec<String>, NativeBuildError> {
    let mut libraries = Vec::new();
    let mut seen = HashSet::new();
    for source_id in source_ids {
        let syntax = db.parse(*source_id).value;
        for item in &syntax.items {
            let ItemSyntax::Directive(directive) = item else {
                continue;
            };
            let Some((selector, library)) = parse_link_system_library_directive(&directive.expr)? else {
                continue;
            };
            if target_selector_matches(selector, target) && seen.insert(library.clone()) {
                libraries.push(library);
            }
        }
    }
    Ok(libraries)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetSelector {
    All,
    Linux,
    X86_64,
    Aarch64,
    LinuxX86_64,
    LinuxAarch64,
}

fn parse_link_system_library_directive(
    expr: &ExprSyntax,
) -> Result<Option<(TargetSelector, String)>, NativeBuildError> {
    let ExprSyntax::Call(callee, args) = expr else {
        return Ok(None);
    };
    let ExprSyntax::Builtin(name) = callee.as_ref() else {
        return Ok(None);
    };
    if name.name != "linkSystemLibrary" {
        return Ok(None);
    }
    match args.as_slice() {
        [selector, ExprSyntax::String(library, _)] => Ok(Some((
            parse_target_selector_expr(selector)?,
            library.clone(),
        ))),
        _ => Err(NativeBuildError::Config(
            "@linkSystemLibrary expects `(.target, \"name\")`".to_string(),
        )),
    }
}

fn parse_target_selector_expr(expr: &ExprSyntax) -> Result<TargetSelector, NativeBuildError> {
    let ExprSyntax::InferredMember(member) = expr else {
        return Err(NativeBuildError::Config(
            "@linkSystemLibrary target selector must be an inferred member like `.linux`"
                .to_string(),
        ));
    };
    match member.name.as_str() {
        "all" => Ok(TargetSelector::All),
        "linux" => Ok(TargetSelector::Linux),
        "x86_64" => Ok(TargetSelector::X86_64),
        "aarch64" => Ok(TargetSelector::Aarch64),
        "linux_x86_64" => Ok(TargetSelector::LinuxX86_64),
        "linux_aarch64" => Ok(TargetSelector::LinuxAarch64),
        other => Err(NativeBuildError::Config(format!(
            "unknown @linkSystemLibrary target selector `.{other}`"
        ))),
    }
}

fn target_selector_matches(selector: TargetSelector, target: Target) -> bool {
    match selector {
        TargetSelector::All => true,
        TargetSelector::Linux => matches!(target.os, TargetOs::Linux),
        TargetSelector::X86_64 => matches!(target.arch, TargetArch::X86_64),
        TargetSelector::Aarch64 => matches!(target.arch, TargetArch::Aarch64),
        TargetSelector::LinuxX86_64 => target == Target::LINUX_X86_64,
        TargetSelector::LinuxAarch64 => target == Target::LINUX_AARCH64,
    }
}

fn linker_accepts_clang_target_flag(linker: &Path) -> bool {
    linker
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name.contains("clang"))
}

pub(crate) fn module_uses_alloc_runtime(module: &MirModule) -> bool {
    module.functions.iter().any(|function| {
        function.gc_enabled
            || function.return_type.uses_gc_managed_refs()
            || function.locals.iter().any(|local| local.ty.uses_gc_managed_refs())
            || function
                .blocks
                .iter()
                .any(|block| terminator_uses_alloc_runtime(&block.terminator))
            || function.blocks.iter().any(|block| {
                block.statements.iter().any(|statement| match statement {
                    Statement::Assign { value, .. } | Statement::Eval { value, .. } => {
                        rvalue_uses_alloc_runtime(value)
                    }
                })
            })
    })
}

fn terminator_uses_alloc_runtime(terminator: &ysa_mir::Terminator) -> bool {
    match terminator {
        ysa_mir::Terminator::Return { value, .. } => value
            .as_ref()
            .is_some_and(operand_uses_alloc_runtime),
        ysa_mir::Terminator::Goto { .. } => false,
        ysa_mir::Terminator::Switch { discr, .. } => operand_uses_alloc_runtime(discr),
    }
}

fn rvalue_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::Use { ty, operand, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(operand)
        }
        Rvalue::Binary { ty, lhs, rhs, .. } | Rvalue::Compare { ty, lhs, rhs, .. } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(lhs)
                || operand_uses_alloc_runtime(rhs)
        }
        Rvalue::AggregateStruct { ty, fields, .. } => {
            ty.uses_gc_managed_refs() || fields.iter().any(operand_uses_alloc_runtime)
        }
        Rvalue::Variant { ty, payload, .. } => {
            ty.uses_gc_managed_refs()
                || payload
                    .as_ref()
                    .is_some_and(|operand| operand_uses_alloc_runtime(operand))
        }
        Rvalue::AddressOf { ty, .. } => ty.uses_gc_managed_refs(),
        Rvalue::Not { operand, .. } => operand_uses_alloc_runtime(operand),
        Rvalue::GcEnable { .. } => true,
        Rvalue::Collect { allocator, .. } => matches!(
            allocator,
            ysa_sema::AllocatorKind::Gc | ysa_sema::AllocatorKind::Arena
        ),
        Rvalue::Realloc {
            allocator,
            ty,
            value,
            count,
            ..
        } => {
            matches!(
                allocator,
                ysa_sema::AllocatorKind::Gc
                    | ysa_sema::AllocatorKind::Arena
                    | ysa_sema::AllocatorKind::C
            ) || ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(value)
                || operand_uses_alloc_runtime(count)
        }
        Rvalue::Free { allocator, value, .. } => {
            matches!(allocator, ysa_sema::AllocatorKind::Arena)
                || operand_uses_alloc_runtime(value)
        }
        Rvalue::Alloc {
            allocator,
            ty,
            element_ty,
            count,
            ..
        } => {
            matches!(
                allocator,
                ysa_sema::AllocatorKind::Gc | ysa_sema::AllocatorKind::Arena
            ) || ty.uses_gc_managed_refs()
                || element_ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(count)
        }
        Rvalue::Call { ty, args, .. } => {
            ty.uses_gc_managed_refs() || args.iter().any(operand_uses_alloc_runtime)
        }
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => {
            element_ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(slice)
                || operand_uses_alloc_runtime(index)
        }
    }
}

fn operand_uses_alloc_runtime(operand: &ysa_mir::Operand) -> bool {
    match operand {
        ysa_mir::Operand::Const(_) => false,
        ysa_mir::Operand::Copy(_) => false,
    }
}

fn build_alloc_runtime_staticlib(
    target: Target,
    profile: BuildProfile,
) -> Result<PathBuf, NativeBuildError> {
    let workspace_root = workspace_root();
    let mut command = Command::new("cargo");
    command.current_dir(&workspace_root);
    command.arg("build");
    command.arg("-p");
    command.arg("ysa-alloc-runtime");
    command.arg("--target");
    command.arg(target.llvm_triple());
    if matches!(profile, BuildProfile::Release) {
        command.arg("--release");
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(NativeBuildError::LinkFailed {
            command: format!(
                "cargo build -p ysa-alloc-runtime --target {}{}",
                target.llvm_triple(),
                if matches!(profile, BuildProfile::Release) {
                    " --release"
                } else {
                    ""
                }
            ),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let profile_dir = match profile {
        BuildProfile::Dev => "debug",
        BuildProfile::Release => "release",
    };
    let archive = workspace_root
        .join("target")
        .join(target.llvm_triple())
        .join(profile_dir)
        .join("libysa_alloc_runtime.a");
    if !archive.is_file() {
        return Err(NativeBuildError::LinkFailed {
            command: format!(
                "cargo build -p ysa-alloc-runtime --target {}{}",
                target.llvm_triple(),
                if matches!(profile, BuildProfile::Release) {
                    " --release"
                } else {
                    ""
                }
            ),
            stderr: format!(
                "expected allocator runtime archive `{}` was not produced",
                archive.display()
            ),
        });
    }
    Ok(archive)
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn default_output_path(input_path: &str, target: Target) -> PathBuf {
    let path = Path::new(input_path);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("a.out");
    let mut output = path.with_file_name(stem);
    if !target.executable_extension().is_empty() {
        output.set_extension(target.executable_extension());
    }
    output
}

pub(crate) fn unique_temp_dir(prefix: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_nanos();
    path.push(format!("{prefix}-{}-{nanos}", std::process::id()));
    path
}
