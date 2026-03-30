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

    link_native_executable(&toolchain, &object_paths, &shim_path, &executable_path)?;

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
        .unwrap_or_else(|| PathBuf::from("clang"));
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
    shim_path: &Path,
    executable_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = Command::new(&toolchain.linker);
    command.arg(format!("--target={}", toolchain.target.llvm_triple()));
    if let Some(sysroot) = toolchain.sysroot.as_deref() {
        command.arg(format!("--sysroot={}", sysroot.display()));
    }
    command.args(&toolchain.link_args);
    command.arg(shim_path);
    command.args(object_paths);
    command.arg("-o");
    command.arg(executable_path);

    let output = command.output()?;
    if output.status.success() {
        return Ok(());
    }

    Err(NativeBuildError::LinkFailed {
        command: format!(
            "{} --target={}{}{} {} {} -o {}",
            toolchain.linker.display(),
            toolchain.target.llvm_triple(),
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
            executable_path.display()
        ),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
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
