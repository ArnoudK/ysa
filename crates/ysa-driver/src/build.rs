use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use ysa_backend_llvm::{
    CodegenOptions, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel, emit_object,
};
use ysa_db::Database;
use ysa_diagnostics::Diagnostic;
use ysa_mir::{MirModule, Rvalue, Statement};
use ysa_sema::{
    AbiKind, AllocatorKind, ComptimeModuleInput, LinkDirective, LinkDirectiveKind, Value,
    collect_link_directives_with_modules, validate_native_c_extern_proc_signature,
};
use ysa_target::{Target, TargetArch, TargetOs};

use crate::{
    alloc_metrics::allocation_metrics,
    config::{
        load_project_config_for_input, merge_llvm_options, merge_toolchain_options,
        resolve_llvm_target_options, target_config_key,
    },
    entry::{build_entry_shim, validate_native_entry},
    source::{load_source_graph, normalize_path},
    types::{
        AARCH64_SYSROOT_ENV, BackendKind, BuildProfile, CompileMetrics, CompileOutput,
        NativeBuildArtifact, NativeBuildDefaults, NativeBuildError, NativeBuildMetrics,
        NativeBuildOptions, NativeRunner, NativeToolchain, NativeToolchainOptions,
    },
};

pub fn compile_text(path: impl Into<String>, text: impl Into<String>) -> CompileOutput {
    let allocation_started = allocation_metrics();
    let (db, source_id) = Database::from_source(path, text);
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mut diagnostics = db.diagnostics(source_id);
    let mut metrics = CompileMetrics::default();
    let mir = if diagnostics.is_empty() {
        let mir_pipeline_started = Instant::now();
        let result = db.mir(source_id);
        metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
        diagnostics = result.diagnostics;
        diagnostics.is_empty().then(|| {
            metrics.mir_stats = Some(result.value.stats());
            result.value
        })
    } else {
        None
    };

    metrics.allocations = allocation_metrics().delta_since(allocation_started);

    CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        metrics,
        diagnostics,
    }
}

pub fn compile_path(path: impl Into<String>) -> Result<CompileOutput, std::io::Error> {
    let allocation_started = allocation_metrics();
    let path = path.into();
    let root_path = normalize_path(Path::new(&path));
    let mut db = Database::new();
    let mut visited = HashSet::new();
    let source_id = load_source_graph(&mut db, &root_path, &mut visited)?;
    let source_ids = db.all_source_ids();
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mut diagnostics = source_ids
        .iter()
        .flat_map(|source_id| db.diagnostics(*source_id))
        .collect::<Vec<_>>();
    let mut metrics = CompileMetrics::default();
    let mir = if diagnostics.is_empty() {
        let mir_pipeline_started = Instant::now();
        let mir_diagnostics = db.mir_diagnostics(source_id);
        diagnostics.extend(mir_diagnostics);
        if diagnostics.is_empty() {
            let mir = db.mir(source_id).value;
            metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
            metrics.mir_stats = Some(mir.stats());
            Some(mir)
        } else {
            metrics.mir_pipeline_duration = Some(mir_pipeline_started.elapsed());
            None
        }
    } else {
        None
    };

    metrics.allocations = allocation_metrics().delta_since(allocation_started);

    Ok(CompileOutput {
        db,
        source_id,
        source_ids,
        source,
        syntax,
        typed,
        mir,
        metrics,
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
    let Some(main_mir) = output.mir.as_ref() else {
        panic!("valid compile output must include MIR");
    };
    let native_c_extern_signature_diagnostics =
        validate_native_c_extern_signatures(&output.db, &output.source_ids, options.target);
    if !native_c_extern_signature_diagnostics.is_empty() {
        return Err(NativeBuildError::Diagnostics(
            native_c_extern_signature_diagnostics,
        ));
    }

    validate_native_entry(main_mir)?;
    let link_directives = collect_link_directives(&output.db, &output.source_ids, options.target)
        .map_err(NativeBuildError::Diagnostics)?;
    let system_libraries =
        collect_native_system_libraries(&link_directives).map_err(NativeBuildError::Diagnostics)?;

    let executable_path = options
        .output_path
        .clone()
        .unwrap_or_else(|| default_output_path(input_path, options.target));
    let object_path = executable_path.with_extension(options.target.object_extension());
    if let Some(parent) = object_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let shim_source = build_entry_shim(
        main_mir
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
        Some(build_alloc_runtime_staticlib(
            options.target,
            options.profile,
        )?)
    } else {
        None
    };
    let mut object_paths = Vec::with_capacity(output.source_ids.len());
    let object_emission_started = Instant::now();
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
    let object_emission_duration = object_emission_started.elapsed();

    let link_started = Instant::now();
    link_native_executable(
        &toolchain,
        &object_paths,
        alloc_runtime_archive.as_deref(),
        &system_libraries,
        &shim_path,
        &executable_path,
    )?;
    let link_duration = link_started.elapsed();

    Ok(NativeBuildArtifact {
        execution_plan: build_execution_plan(&toolchain, &executable_path),
        executable_path,
        object_path,
        metrics: NativeBuildMetrics {
            compile: output.metrics,
            object_emission_duration,
            link_duration,
            object_count: object_paths.len(),
        },
    })
}

fn validate_native_c_extern_signatures(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
    target: Target,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for source_id in source_ids {
        let typed = db.typed_module(*source_id).value;
        let mir = db.mir(*source_id).value;
        for decl in &typed.module.decls {
            let ysa_sema::Decl::Const(item) = decl else {
                continue;
            };
            let Some(Value::ExternProc { abi, ty, .. }) = item.value.const_value.as_ref() else {
                continue;
            };
            if !matches!(abi, AbiKind::C) {
                continue;
            }

            let result = validate_native_c_extern_proc_signature(ty, target, |aggregate| {
                mir.structs
                    .get(&(aggregate.module_key.clone()?, aggregate.decl_id))
                    .map(|shape| shape.field_types.as_slice())
            });
            if let Err(message) = result {
                diagnostics.push(Diagnostic::error(message, Some(item.value.span)));
            }
        }
    }

    diagnostics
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
        } => std::env::var_os(AARCH64_SYSROOT_ENV)
            .map(PathBuf::from)
            .or_else(discover_aarch64_linux_sysroot),
        _ => None,
    }
}

fn discover_aarch64_linux_sysroot() -> Option<PathBuf> {
    let gcc_sysroot = Command::new("aarch64-linux-gnu-gcc")
        .arg("-print-sysroot")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_dir());
    if gcc_sysroot.is_some() {
        return gcc_sysroot;
    }

    ["/usr/aarch64-linux-gnu", "/usr/aarch64-linux-gnu/libc"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_dir())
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
    if matches!(toolchain.target.os, TargetOs::Linux) {
        command.arg("-no-pie");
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
                " -no-pie".to_string()
            } else {
                format!(" -no-pie {}", toolchain.link_args.join(" "))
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

fn collect_link_directives(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
    target: Target,
) -> Result<Vec<LinkDirective>, Vec<Diagnostic>> {
    let mut modules = source_ids
        .iter()
        .map(|source_id| {
            (
                db.parse(*source_id).value,
                db.declared_module(*source_id).value,
            )
        })
        .collect::<Vec<_>>();
    let Some((current, imported_storage)) = modules.split_first_mut() else {
        return Ok(Vec::new());
    };
    let current = ComptimeModuleInput {
        module: &current.0,
        declared: &current.1,
    };
    let imported = imported_storage
        .iter()
        .map(|entry| ComptimeModuleInput {
            module: &entry.0,
            declared: &entry.1,
        })
        .collect::<Vec<_>>();
    let result = collect_link_directives_with_modules(current, &imported, target);
    if result.diagnostics.is_empty() {
        Ok(result.directives)
    } else {
        Err(result.diagnostics)
    }
}

fn collect_native_system_libraries(
    directives: &[LinkDirective],
) -> Result<Vec<String>, Vec<Diagnostic>> {
    let mut libraries = Vec::new();
    let mut seen = HashSet::new();
    let mut diagnostics = Vec::new();

    for directive in directives {
        match directive.kind {
            LinkDirectiveKind::SystemLibrary => {
                if seen.insert(directive.name.clone()) {
                    libraries.push(directive.name.clone());
                }
            }
            LinkDirectiveKind::JsModule => diagnostics.push(Diagnostic::error(
                format!(
                    "native builds do not support JavaScript module link requirements; `{}` requires a JavaScript module dependency",
                    directive.name
                ),
                Some(directive.span),
            )),
        }
    }

    if diagnostics.is_empty() {
        Ok(libraries)
    } else {
        Err(diagnostics)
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
            || function
                .locals
                .iter()
                .any(|local| local.ty.uses_gc_managed_refs())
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
        ysa_mir::Terminator::Return { value, .. } => {
            value.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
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
        Rvalue::Cast { ty, value, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(value)
        }
        Rvalue::Not { operand, .. } => operand_uses_alloc_runtime(operand),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => true,
        Rvalue::GcAllocator { gc, .. } => operand_uses_alloc_runtime(gc),
        Rvalue::Collect { gc, .. } => operand_uses_alloc_runtime(gc),
        Rvalue::Realloc { .. } => true,
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => operand_uses_alloc_runtime(allocator_value) || operand_uses_alloc_runtime(value),
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            operand_uses_alloc_runtime(dst)
                || operand_uses_alloc_runtime(src)
                || count.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::MemSet { dst, value, .. } => {
            operand_uses_alloc_runtime(dst) || operand_uses_alloc_runtime(value)
        }
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(slice)
                || operand_uses_alloc_runtime(start)
                || end.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || alloc_value_uses_alloc_runtime(allocator_value)
                || element_ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(count)
        }
        Rvalue::Call { ty, args, .. } => {
            ty.uses_gc_managed_refs() || args.iter().any(operand_uses_alloc_runtime)
        }
        Rvalue::CallPtr {
            ty, callee, args, ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(callee)
                || args.iter().any(operand_uses_alloc_runtime)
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

fn alloc_value_uses_alloc_runtime(operand: &ysa_mir::Operand) -> bool {
    match operand {
        ysa_mir::Operand::Const(ysa_mir::Constant::Allocator(kind)) => {
            matches!(kind, AllocatorKind::Arena | AllocatorKind::Gc)
        }
        ysa_mir::Operand::Const(_) => false,
        ysa_mir::Operand::Copy(_) => true,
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

pub(crate) fn default_output_path(input_path: &str, target: Target) -> PathBuf {
    let path = Path::new(input_path);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("a.out");
    let mut output = PathBuf::from("out").join(stem);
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
