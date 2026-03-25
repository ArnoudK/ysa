use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Deserialize;
use ysa_backend_llvm::{
    BackendError, CodegenOptions, ENTRY_WRAPPER_NAME, ExecutionPlan, LlvmCodeModel,
    LlvmRelocationModel, LlvmTargetOptions, Target, TargetArch, TargetOs, emit_object,
};
use ysa_db::{Database, SourceId};
use ysa_diagnostics::{Diagnostic, SourceFile};
use ysa_mir::MirModule;
use ysa_sema::{Type, TypedModule};
use ysa_syntax::{ExprSyntax, ItemSyntax, ModuleSyntax, StmtSyntax, StructMemberSyntax, parse};

pub struct CompileOutput {
    pub db: Database,
    pub source_id: SourceId,
    pub source: SourceFile,
    pub syntax: Arc<ModuleSyntax>,
    pub typed: Arc<TypedModule>,
    pub mir: Arc<MirModule>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeBuildDefaults {
    pub target: Target,
    pub backend: BackendKind,
    pub profile: BuildProfile,
}

#[derive(Clone, Debug)]
pub struct NativeBuildOptions {
    pub target: Target,
    pub output_path: Option<PathBuf>,
    pub backend: BackendKind,
    pub profile: BuildProfile,
    pub llvm: NativeLlvmOptions,
    pub toolchain: NativeToolchainOptions,
}

impl Default for NativeBuildOptions {
    fn default() -> Self {
        Self {
            target: host_target().unwrap_or(Target::LINUX_X86_64),
            output_path: None,
            backend: BackendKind::Llvm,
            profile: BuildProfile::Dev,
            llvm: NativeLlvmOptions::default(),
            toolchain: NativeToolchainOptions::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct NativeBuildArtifact {
    pub executable_path: PathBuf,
    pub object_path: PathBuf,
    pub execution_plan: ExecutionPlan,
}

#[derive(Clone, Debug, Default)]
pub struct NativeRunOptions {
    pub build: NativeBuildOptions,
    pub program_args: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NativeLlvmOptions {
    pub cpu: Option<String>,
    pub features: Vec<String>,
    pub reloc_model: Option<LlvmRelocationModel>,
    pub code_model: Option<LlvmCodeModel>,
}

#[derive(Clone, Debug, Default)]
pub struct NativeToolchainOptions {
    pub linker: Option<PathBuf>,
    pub sysroot: Option<PathBuf>,
    pub runner: Option<Vec<String>>,
    pub link_args: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeToolchain {
    pub target: Target,
    pub linker: PathBuf,
    pub sysroot: Option<PathBuf>,
    pub runner: NativeRunner,
    pub link_args: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    Llvm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildProfile {
    Dev,
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeRunner {
    Direct,
    Command { program: String, args: Vec<String> },
}

const AARCH64_SYSROOT_ENV: &str = "YSA_AARCH64_LINUX_SYSROOT";
const PROJECT_CONFIG_FILE: &str = "ysa.toml";

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectConfigFile {
    #[serde(default)]
    build: ProjectBuildConfig,
    #[serde(default)]
    targets: HashMap<String, ProjectTargetConfig>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectBuildConfig {
    default_target: Option<String>,
    backend: Option<String>,
    profile: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectTargetConfig {
    backend: Option<String>,
    #[serde(default)]
    link: ProjectLinkConfig,
    #[serde(default)]
    runtime: ProjectRuntimeConfig,
    #[serde(default)]
    llvm: ProjectLlvmConfig,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectLinkConfig {
    linker: Option<PathBuf>,
    sysroot: Option<PathBuf>,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectRuntimeConfig {
    runner: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectLlvmConfig {
    cpu: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    relocation_model: Option<String>,
    code_model: Option<String>,
}

#[derive(Debug)]
pub enum NativeBuildError {
    Io(io::Error),
    Diagnostics(Vec<Diagnostic>),
    Backend(BackendError),
    Config(String),
    Unsupported(String),
    LinkFailed { command: String, stderr: String },
}

impl From<io::Error> for NativeBuildError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<BackendError> for NativeBuildError {
    fn from(value: BackendError) -> Self {
        Self::Backend(value)
    }
}

pub fn compile_text(path: impl Into<String>, text: impl Into<String>) -> CompileOutput {
    let (db, source_id) = Database::from_source(path, text);
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mir = db.mir(source_id).value;
    let diagnostics = db.diagnostics(source_id);

    CompileOutput {
        db,
        source_id,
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
    let source = db.source(source_id).clone();
    let syntax = db.parse(source_id).value;
    let typed = db.typed_module(source_id).value;
    let mir = db.mir(source_id).value;
    let diagnostics = db.diagnostics(source_id);

    Ok(CompileOutput {
        db,
        source_id,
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

    let object = match options.backend {
        BackendKind::Llvm => emit_object(
            &output.mir,
            &CodegenOptions {
                target: options.target,
                emit_ir: false,
                optimize: matches!(options.profile, BuildProfile::Release),
                llvm: resolve_llvm_target_options(&merged_llvm),
            },
        )?,
    };

    let executable_path = options
        .output_path
        .clone()
        .unwrap_or_else(|| default_output_path(input_path, options.target));
    let object_path = executable_path.with_extension(options.target.object_extension());
    if let Some(parent) = object_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&object_path, object)?;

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

    link_native_executable(&toolchain, &object_path, &shim_path, &executable_path)?;

    Ok(NativeBuildArtifact {
        execution_plan: build_execution_plan(&toolchain, &executable_path),
        executable_path,
        object_path,
    })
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

pub fn parse_llvm_relocation_model_name(value: &str) -> Option<LlvmRelocationModel> {
    match value {
        "default" => Some(LlvmRelocationModel::Default),
        "static" => Some(LlvmRelocationModel::Static),
        "pic" => Some(LlvmRelocationModel::Pic),
        "dynamic-no-pic" => Some(LlvmRelocationModel::DynamicNoPic),
        _ => None,
    }
}

pub fn parse_llvm_code_model_name(value: &str) -> Option<LlvmCodeModel> {
    match value {
        "default" => Some(LlvmCodeModel::Default),
        "small" => Some(LlvmCodeModel::Small),
        "kernel" => Some(LlvmCodeModel::Kernel),
        "medium" => Some(LlvmCodeModel::Medium),
        "large" => Some(LlvmCodeModel::Large),
        _ => None,
    }
}

fn host_target_for(arch: &str, os: &str) -> Result<Target, NativeBuildError> {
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

fn validate_native_entry(mir: &MirModule) -> Result<(), NativeBuildError> {
    let main = mir
        .functions
        .iter()
        .find(|function| function.name == "main")
        .ok_or_else(|| NativeBuildError::Unsupported("no `main` procedure found".to_string()))?;
    if main.param_count > 1 {
        return Err(NativeBuildError::Unsupported(
            "native codegen currently supports only `main()` or `main(args: []string)`".to_string(),
        ));
    }
    if main.param_count == 1
        && !matches!(
            main.locals.first().map(|local| &local.ty),
            Some(Type::Slice(element)) if matches!(element.as_ref(), Type::String)
        )
    {
        return Err(NativeBuildError::Unsupported(
            "native codegen only supports a single `[]string` parameter for `main`".to_string(),
        ));
    }
    match main.return_type {
        Type::Unit
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::Isize
        | Type::Usize => Ok(()),
        ref other => Err(NativeBuildError::Unsupported(format!(
            "native entry status handling for `main` returning `{}` is not implemented yet",
            other.display()
        ))),
    }
}

fn build_entry_shim(main: &ysa_mir::MirFunction) -> Result<String, NativeBuildError> {
    let arg_prefix = if main.param_count == 1 {
        "#include <stdint.h>\n#include <stdlib.h>\n#include <string.h>\ntypedef struct { uint64_t len; const void *ptr; } ysa_string;\ntypedef struct { uint64_t len; const ysa_string *ptr; } ysa_slice_string;\n"
    } else {
        ""
    };
    let source = match main.return_type {
        Type::Unit => format!(
            "{arg_prefix}{decl}\nint main(int argc, char **argv) {{\n{setup}    {ENTRY_WRAPPER_NAME}({call_args});\n    return 0;\n}}\n",
            decl = entry_decl(main, "void"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        Type::Bool => format!(
            "{arg_prefix}#include <stdbool.h>\n{decl}\nint main(int argc, char **argv) {{\n{setup}    _Bool value = {ENTRY_WRAPPER_NAME}({call_args});\n    return value ? 0 : 1;\n}}\n",
            decl = entry_decl(main, "_Bool"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Isize => format!(
            "{arg_prefix}{decl}\nint main(int argc, char **argv) {{\n{setup}    long long value = {ENTRY_WRAPPER_NAME}({call_args});\n    return (int)value;\n}}\n",
            decl = entry_decl(main, "long long"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::Usize => format!(
            "{arg_prefix}{decl}\nint main(int argc, char **argv) {{\n{setup}    unsigned long long value = {ENTRY_WRAPPER_NAME}({call_args});\n    return (int)value;\n}}\n",
            decl = entry_decl(main, "unsigned long long"),
            setup = entry_setup(main),
            call_args = entry_call_args(main),
        ),
        ref other => {
            return Err(NativeBuildError::Unsupported(format!(
                "native entry shim for `main` returning `{}` is not implemented yet",
                other.display()
            )));
        }
    };
    Ok(source)
}

fn entry_decl(main: &ysa_mir::MirFunction, return_ty: &str) -> String {
    if main.param_count == 1 {
        format!("extern {return_ty} {ENTRY_WRAPPER_NAME}(ysa_slice_string args);")
    } else {
        format!("extern {return_ty} {ENTRY_WRAPPER_NAME}(void);")
    }
}

fn entry_setup(main: &ysa_mir::MirFunction) -> &'static str {
    if main.param_count == 1 {
        "    int count = argc > 0 ? argc - 1 : 0;\n    ysa_string *items = count > 0 ? (ysa_string *)malloc(sizeof(ysa_string) * (size_t)count) : NULL;\n    for (int i = 0; i < count; ++i) {\n        items[i].len = (uint64_t)strlen(argv[i + 1]);\n        items[i].ptr = argv[i + 1];\n    }\n    ysa_slice_string args = { (uint64_t)count, items };\n"
    } else {
        ""
    }
}

fn entry_call_args(main: &ysa_mir::MirFunction) -> &'static str {
    if main.param_count == 1 { "args" } else { "" }
}

fn load_project_config_for_input(
    input_path: &str,
) -> Result<Option<ProjectConfigFile>, NativeBuildError> {
    let Some(config_path) = find_project_config_path(Path::new(input_path)) else {
        return Ok(None);
    };
    let source = fs::read_to_string(&config_path)?;
    let mut config = toml::from_str::<ProjectConfigFile>(&source).map_err(|error| {
        NativeBuildError::Config(format!(
            "failed to parse {}: {error}",
            config_path.display()
        ))
    })?;
    normalize_project_config_paths(
        config_path.parent().unwrap_or_else(|| Path::new(".")),
        &mut config,
    );
    Ok(Some(config))
}

fn normalize_project_config_paths(base_dir: &Path, config: &mut ProjectConfigFile) {
    for target in config.targets.values_mut() {
        if let Some(linker) = &mut target.link.linker
            && linker.is_relative()
        {
            *linker = base_dir.join(&*linker);
        }
        if let Some(sysroot) = &mut target.link.sysroot
            && sysroot.is_relative()
        {
            *sysroot = base_dir.join(&*sysroot);
        }
    }
}

fn find_project_config_path(input_path: &Path) -> Option<PathBuf> {
    let mut dir = input_path.parent().unwrap_or_else(|| Path::new("."));
    loop {
        let candidate = dir.join(PROJECT_CONFIG_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
        let Some(parent) = dir.parent() else {
            return None;
        };
        dir = parent;
    }
}

fn target_config_key(target: Target) -> &'static str {
    match target {
        Target::LINUX_X86_64 => "x86_64-linux",
        Target::LINUX_AARCH64 => "aarch64-linux",
    }
}

fn merge_toolchain_options(
    project: Option<&ProjectTargetConfig>,
    cli: &NativeToolchainOptions,
) -> NativeToolchainOptions {
    NativeToolchainOptions {
        linker: cli
            .linker
            .clone()
            .or_else(|| project.and_then(|config| config.link.linker.clone())),
        sysroot: cli
            .sysroot
            .clone()
            .or_else(|| project.and_then(|config| config.link.sysroot.clone())),
        runner: cli
            .runner
            .clone()
            .or_else(|| project.and_then(|config| config.runtime.runner.clone())),
        link_args: if cli.link_args.is_empty() {
            project
                .map(|config| config.link.args.clone())
                .unwrap_or_default()
        } else {
            cli.link_args.clone()
        },
    }
}

fn merge_llvm_options(
    project: Option<&ProjectTargetConfig>,
    cli: &NativeLlvmOptions,
) -> Result<NativeLlvmOptions, NativeBuildError> {
    let project_llvm = project.map(|config| &config.llvm);
    let relocation_model = match cli.reloc_model {
        Some(value) => Some(value),
        None => match project_llvm.and_then(|config| config.relocation_model.as_deref()) {
            Some(value) => Some(parse_llvm_relocation_model_name(value).ok_or_else(|| {
                NativeBuildError::Config(format!("unknown llvm.relocation_model `{value}`"))
            })?),
            None => None,
        },
    };
    let code_model = match cli.code_model {
        Some(value) => Some(value),
        None => match project_llvm.and_then(|config| config.code_model.as_deref()) {
            Some(value) => Some(parse_llvm_code_model_name(value).ok_or_else(|| {
                NativeBuildError::Config(format!("unknown llvm.code_model `{value}`"))
            })?),
            None => None,
        },
    };

    Ok(NativeLlvmOptions {
        cpu: cli
            .cpu
            .clone()
            .or_else(|| project_llvm.and_then(|config| config.cpu.clone())),
        features: if cli.features.is_empty() {
            project_llvm
                .map(|config| config.features.clone())
                .unwrap_or_default()
        } else {
            cli.features.clone()
        },
        reloc_model: relocation_model,
        code_model,
    })
}

fn resolve_llvm_target_options(options: &NativeLlvmOptions) -> LlvmTargetOptions {
    LlvmTargetOptions {
        cpu: options.cpu.clone().unwrap_or_else(|| "generic".to_string()),
        features: options.features.clone(),
        reloc_model: options.reloc_model.unwrap_or(LlvmRelocationModel::Default),
        code_model: options.code_model.unwrap_or(LlvmCodeModel::Default),
    }
}

fn resolve_toolchain(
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
    object_path: &Path,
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
    command.arg(object_path);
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
            object_path.display(),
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

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time before unix epoch")
        .as_nanos();
    path.push(format!("{prefix}-{}-{nanos}", std::process::id()));
    path
}

fn load_source_graph(
    db: &mut Database,
    path: &str,
    visited: &mut HashSet<String>,
) -> Result<SourceId, std::io::Error> {
    if visited.contains(path) {
        return Ok(source_id_by_path(db, path).expect("visited source must exist in db"));
    }

    let source = fs::read_to_string(path)?;
    let source_id = db.insert_source(path.to_string(), source.clone());
    visited.insert(path.to_string());

    let parsed = parse(&source);
    for import in collect_source_imports(&parsed.module) {
        let import_path = normalize_relative_import(path, &import);
        load_source_graph(db, &import_path, visited)?;
    }

    Ok(source_id)
}

fn collect_source_imports(module: &ModuleSyntax) -> Vec<String> {
    let mut imports = Vec::new();
    for item in &module.items {
        collect_item_imports(item, &mut imports);
    }
    imports
}

fn collect_item_imports(item: &ItemSyntax, imports: &mut Vec<String>) {
    match item {
        ItemSyntax::Struct(item) => {
            for member in &item.members {
                if let StructMemberSyntax::Item(item) = member {
                    collect_item_imports(item, imports);
                }
            }
        }
        ItemSyntax::Proc(item) => {
            for statement in &item.body.statements {
                collect_stmt_imports(statement, imports);
            }
        }
    }
}

fn collect_stmt_imports(statement: &StmtSyntax, imports: &mut Vec<String>) {
    match statement {
        StmtSyntax::Binding(binding) => collect_expr_imports(&binding.value, imports),
        StmtSyntax::Assign(assign) => collect_expr_imports(&assign.value, imports),
        StmtSyntax::Match(match_stmt) => {
            collect_expr_imports(&match_stmt.value, imports);
            for arm in &match_stmt.arms {
                for statement in &arm.block.statements {
                    collect_stmt_imports(statement, imports);
                }
            }
        }
        StmtSyntax::Return(Some(expr)) | StmtSyntax::Expr(expr) => {
            collect_expr_imports(expr, imports)
        }
        StmtSyntax::Return(None) => {}
    }
}

fn collect_expr_imports(expr: &ExprSyntax, imports: &mut Vec<String>) {
    match expr {
        ExprSyntax::Call(callee, args) => {
            if let ExprSyntax::Builtin(name) = callee.as_ref()
                && name.name == "import"
                && let Some(ExprSyntax::String(target, _)) = args.first()
                && target.starts_with('.')
                && target.ends_with(".ysa")
            {
                imports.push(target.clone());
            }
            collect_expr_imports(callee, imports);
            for arg in args {
                collect_expr_imports(arg, imports);
            }
        }
        ExprSyntax::Field(base, _) => collect_expr_imports(base, imports),
        ExprSyntax::StructValue(_, fields, _) => {
            for field in fields {
                collect_expr_imports(&field.value, imports);
            }
        }
        _ => {}
    }
}

fn source_id_by_path(db: &Database, path: &str) -> Option<SourceId> {
    db.source_id_for_path(path)
}

fn normalize_relative_import(current_path: &str, import: &str) -> String {
    let base_dir = Path::new(current_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    normalize_path(&base_dir.join(import))
}

fn normalize_path(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir => normalized.push("/"),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf, process::Command};

    use ysa_backend_llvm::{LlvmCodeModel, LlvmRelocationModel, Target};

    use super::{
        AARCH64_SYSROOT_ENV, BackendKind, BuildProfile, NativeBuildError, NativeBuildOptions,
        NativeLlvmOptions, NativeRunner, NativeToolchainOptions, build_defaults_for_input,
        build_native_executable, host_target, host_target_for, load_project_config_for_input,
        merge_llvm_options, merge_toolchain_options, parse_profile_name, parse_target_name,
        resolve_toolchain, unique_temp_dir,
    };

    #[test]
    fn host_toolchain_defaults_to_direct_runner() {
        let toolchain =
            resolve_toolchain(host_target().unwrap(), &NativeToolchainOptions::default()).unwrap();
        assert_eq!(toolchain.linker, std::path::PathBuf::from("clang"));
        assert_eq!(toolchain.sysroot, None);
        assert_eq!(toolchain.runner, NativeRunner::Direct);
    }

    #[test]
    fn host_target_rejects_non_linux_hosts() {
        match host_target_for("x86_64", "macos") {
            Err(NativeBuildError::Unsupported(message)) => {
                assert!(message.contains("host OS `macos` is not supported yet"));
            }
            other => panic!("expected unsupported host OS error, got {other:?}"),
        }
    }

    #[test]
    fn aarch64_toolchain_uses_qemu_with_explicit_sysroot() {
        let temp_dir = unique_temp_dir("ysa-driver-sysroot-test");
        fs::create_dir_all(&temp_dir).unwrap();

        let toolchain = resolve_toolchain(
            Target::LINUX_AARCH64,
            &NativeToolchainOptions {
                linker: None,
                sysroot: Some(temp_dir.clone()),
                runner: None,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(toolchain.sysroot, Some(temp_dir.clone()));
        assert_eq!(
            toolchain.runner,
            NativeRunner::Command {
                program: "qemu-aarch64".to_string(),
                args: vec!["-L".to_string(), temp_dir.to_string_lossy().into_owned()],
            }
        );
    }

    #[test]
    fn loads_nearest_project_config_and_resolves_relative_paths() {
        let temp_dir = unique_temp_dir("ysa-driver-config-test");
        let project_dir = temp_dir.join("project");
        let src_dir = project_dir.join("src");
        let sysroot_dir = project_dir.join("toolchains/sysroot");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&sysroot_dir).unwrap();
        let source_path = src_dir.join("main.ysa");
        fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
        fs::write(
            project_dir.join("ysa.toml"),
            r#"
                [targets."aarch64-linux"]
                [targets."aarch64-linux".link]
                linker = "./toolchains/linker"
                sysroot = "./toolchains/sysroot"

                [targets."aarch64-linux".runtime]
                runner = ["qemu-aarch64", "-L", "./toolchains/sysroot"]
            "#,
        )
        .unwrap();

        let config = load_project_config_for_input(source_path.to_str().unwrap())
            .unwrap()
            .unwrap();
        let target = config.targets.get("aarch64-linux").unwrap();

        assert_eq!(
            target.link.linker.as_ref().unwrap(),
            &project_dir.join("toolchains/linker")
        );
        assert_eq!(
            target.link.sysroot.as_ref().unwrap(),
            &project_dir.join("toolchains/sysroot")
        );
        assert_eq!(
            target.runtime.runner.as_ref().unwrap(),
            &vec![
                "qemu-aarch64".to_string(),
                "-L".to_string(),
                "./toolchains/sysroot".to_string()
            ]
        );
    }

    #[test]
    fn cli_toolchain_options_override_project_config() {
        let project = super::ProjectTargetConfig {
            link: super::ProjectLinkConfig {
                linker: Some(PathBuf::from("/project/linker")),
                sysroot: Some(PathBuf::from("/project/sysroot")),
                args: Vec::new(),
            },
            runtime: super::ProjectRuntimeConfig {
                runner: Some(vec!["project-runner".to_string()]),
            },
            ..Default::default()
        };
        let merged = merge_toolchain_options(
            Some(&project),
            &NativeToolchainOptions {
                linker: Some(PathBuf::from("/cli/linker")),
                sysroot: None,
                runner: Some(vec!["cli-runner".to_string(), "--flag".to_string()]),
                ..Default::default()
            },
        );

        assert_eq!(merged.linker, Some(PathBuf::from("/cli/linker")));
        assert_eq!(merged.sysroot, Some(PathBuf::from("/project/sysroot")));
        assert_eq!(
            merged.runner,
            Some(vec!["cli-runner".to_string(), "--flag".to_string()])
        );
    }

    #[test]
    fn rejects_legacy_flat_target_toolchain_keys() {
        let temp_dir = unique_temp_dir("ysa-driver-config-legacy-test");
        let project_dir = temp_dir.join("project");
        let src_dir = project_dir.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let source_path = src_dir.join("main.ysa");
        fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
        fs::write(
            project_dir.join("ysa.toml"),
            r#"
                [targets."aarch64-linux"]
                linker = "./toolchains/linker"
                sysroot = "./toolchains/sysroot"
                runner = ["qemu-aarch64", "-L", "./toolchains/sysroot"]
            "#,
        )
        .unwrap();

        match load_project_config_for_input(source_path.to_str().unwrap()) {
            Err(NativeBuildError::Config(message)) => {
                assert!(message.contains("unknown field"));
                assert!(message.contains("linker"));
            }
            other => panic!("expected config error for legacy target keys, got {other:?}"),
        }
    }

    #[test]
    fn namespaced_target_config_merges_with_cli_and_build_defaults() {
        let project = super::ProjectTargetConfig {
            backend: Some("llvm".to_string()),
            link: super::ProjectLinkConfig {
                linker: Some(PathBuf::from("/project/linker")),
                sysroot: Some(PathBuf::from("/project/sysroot")),
                args: vec!["-fuse-ld=lld".to_string()],
            },
            runtime: super::ProjectRuntimeConfig {
                runner: Some(vec!["project-runner".to_string()]),
            },
            ..Default::default()
        };
        let merged = merge_toolchain_options(
            Some(&project),
            &NativeToolchainOptions {
                linker: Some(PathBuf::from("/cli/linker")),
                runner: Some(vec!["cli-runner".to_string(), "--flag".to_string()]),
                ..Default::default()
            },
        );

        assert_eq!(merged.linker, Some(PathBuf::from("/cli/linker")));
        assert_eq!(merged.sysroot, Some(PathBuf::from("/project/sysroot")));
        assert_eq!(
            merged.runner,
            Some(vec!["cli-runner".to_string(), "--flag".to_string()])
        );
        assert_eq!(merged.link_args, vec!["-fuse-ld=lld".to_string()]);
    }

    #[test]
    fn namespaced_llvm_config_merges_with_cli() {
        let project = super::ProjectTargetConfig {
            llvm: super::ProjectLlvmConfig {
                cpu: Some("neoverse-n1".to_string()),
                features: vec!["+aes".to_string(), "+sha2".to_string()],
                relocation_model: Some("pic".to_string()),
                code_model: Some("small".to_string()),
            },
            ..Default::default()
        };
        let merged = merge_llvm_options(
            Some(&project),
            &NativeLlvmOptions {
                cpu: Some("cortex-a72".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(merged.cpu.as_deref(), Some("cortex-a72"));
        assert_eq!(
            merged.features,
            vec!["+aes".to_string(), "+sha2".to_string()]
        );
        assert_eq!(merged.reloc_model, Some(LlvmRelocationModel::Pic));
        assert_eq!(merged.code_model, Some(LlvmCodeModel::Small));
    }

    #[test]
    fn loads_build_defaults_from_project_config() {
        let temp_dir = unique_temp_dir("ysa-driver-build-defaults-test");
        let project_dir = temp_dir.join("project");
        let src_dir = project_dir.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let source_path = src_dir.join("main.ysa");
        fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
        fs::write(
            project_dir.join("ysa.toml"),
            r#"
                [build]
                default_target = "aarch64-linux"
                backend = "llvm"
                profile = "release"
            "#,
        )
        .unwrap();

        let defaults = build_defaults_for_input(source_path.to_str().unwrap()).unwrap();
        assert_eq!(defaults.target, Target::LINUX_AARCH64);
        assert_eq!(defaults.backend, BackendKind::Llvm);
        assert_eq!(defaults.profile, BuildProfile::Release);
    }

    #[test]
    fn rejects_target_and_profile_aliases() {
        assert_eq!(parse_target_name("x86_64-unknown-linux-gnu"), None);
        assert_eq!(parse_target_name("aarch64-unknown-linux-gnu"), None);
        assert_eq!(parse_profile_name("debug"), None);
    }

    #[test]
    fn rejects_unknown_llvm_target_config_values() {
        let temp_dir = unique_temp_dir("ysa-driver-llvm-config-error-test");
        let project_dir = temp_dir.join("project");
        let src_dir = project_dir.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let sysroot_dir = project_dir.join("toolchains/sysroot");
        fs::create_dir_all(&sysroot_dir).unwrap();
        let source_path = src_dir.join("main.ysa");
        fs::write(&source_path, "main :: proc() i32 { return 1 }").unwrap();
        fs::write(
            project_dir.join("ysa.toml"),
            format!(
                r#"
                [targets."aarch64-linux".link]
                sysroot = "{}"

                [targets."aarch64-linux".llvm]
                relocation_model = "weird"
            "#,
                sysroot_dir.display()
            ),
        )
        .unwrap();

        match build_native_executable(
            source_path.to_str().unwrap(),
            &NativeBuildOptions {
                target: Target::LINUX_AARCH64,
                ..NativeBuildOptions::default()
            },
        ) {
            Err(NativeBuildError::Config(message)) => {
                assert!(message.contains("unknown llvm.relocation_model `weird`"));
            }
            other => panic!("expected config error for invalid llvm target config, got {other:?}"),
        }
    }

    #[test]
    fn builds_and_runs_a_native_host_executable() {
        let temp_dir = unique_temp_dir("ysa-driver-test");
        fs::create_dir_all(&temp_dir).unwrap();
        let source_path = temp_dir.join("main.ysa");
        fs::write(
            &source_path,
            r#"
                main :: proc() i32 {
                    return 41 + 1
                }
            "#,
        )
        .unwrap();

        let artifact = build_native_executable(
            source_path.to_str().unwrap(),
            &NativeBuildOptions {
                target: host_target().unwrap(),
                output_path: Some(temp_dir.join("demo")),
                ..NativeBuildOptions::default()
            },
        )
        .unwrap();

        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(42));
        assert!(output.stdout.is_empty());
    }

    #[test]
    fn builds_and_runs_a_native_host_executable_with_string_args() {
        let temp_dir = unique_temp_dir("ysa-driver-args-test");
        fs::create_dir_all(&temp_dir).unwrap();
        let source_path = temp_dir.join("main.ysa");
        fs::write(
            &source_path,
            r#"
                main :: proc(args: []string) u64 {
                    return args.len
                }
            "#,
        )
        .unwrap();

        let artifact = build_native_executable(
            source_path.to_str().unwrap(),
            &NativeBuildOptions {
                target: host_target().unwrap(),
                output_path: Some(temp_dir.join("demo")),
                ..NativeBuildOptions::default()
            },
        )
        .unwrap();

        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .args(["alpha", "beta", "gamma"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert!(output.stdout.is_empty());
    }

    #[test]
    fn builds_and_runs_a_native_host_executable_with_string_match() {
        let temp_dir = unique_temp_dir("ysa-driver-string-match-test");
        fs::create_dir_all(&temp_dir).unwrap();
        let source_path = temp_dir.join("main.ysa");
        fs::write(
            &source_path,
            r#"
                main :: proc() i32 {
                    value :: "yes"
                    match value {
                        "yes" => {
                            return 7
                        }
                        _ => {
                            return 0
                        }
                    }
                }
            "#,
        )
        .unwrap();

        let artifact = build_native_executable(
            source_path.to_str().unwrap(),
            &NativeBuildOptions {
                target: host_target().unwrap(),
                output_path: Some(temp_dir.join("demo")),
                ..NativeBuildOptions::default()
            },
        )
        .unwrap();

        let output = Command::new(&artifact.execution_plan.program)
            .args(&artifact.execution_plan.args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert!(output.stdout.is_empty());
    }

    #[test]
    fn rejects_top_level_non_proc_main_during_native_build() {
        let temp_dir = unique_temp_dir("ysa-driver-main-reserved-test");
        fs::create_dir_all(&temp_dir).unwrap();
        let source_path = temp_dir.join("main.ysa");
        fs::write(
            &source_path,
            r#"
                main :: struct {
                    value : i32,
                }
            "#,
        )
        .unwrap();

        match build_native_executable(
            source_path.to_str().unwrap(),
            &NativeBuildOptions {
                target: host_target().unwrap(),
                output_path: Some(temp_dir.join("demo")),
                ..NativeBuildOptions::default()
            },
        ) {
            Err(NativeBuildError::Diagnostics(diagnostics)) => {
                assert!(
                    diagnostics
                        .iter()
                        .any(|diag| diag.message.contains("reserved for the program entry proc"))
                );
            }
            other => panic!("expected reserved main diagnostics, got {other:?}"),
        }
    }

    #[test]
    fn aarch64_build_requires_explicit_sysroot() {
        let temp_dir = unique_temp_dir("ysa-driver-aarch64-test");
        fs::create_dir_all(&temp_dir).unwrap();
        let source_path = temp_dir.join("main.ysa");
        fs::write(
            &source_path,
            r#"
                main :: proc() i32 {
                    return 1
                }
            "#,
        )
        .unwrap();

        let previous = std::env::var_os(AARCH64_SYSROOT_ENV);
        unsafe {
            std::env::remove_var(AARCH64_SYSROOT_ENV);
        }

        let result = build_native_executable(
            source_path.to_str().unwrap(),
            &NativeBuildOptions {
                target: Target::LINUX_AARCH64,
                output_path: Some(temp_dir.join("demo")),
                ..NativeBuildOptions::default()
            },
        );

        if let Some(value) = previous {
            unsafe {
                std::env::set_var(AARCH64_SYSROOT_ENV, value);
            }
        }

        match result {
            Err(NativeBuildError::Unsupported(message)) => {
                assert!(message.contains(AARCH64_SYSROOT_ENV));
            }
            other => panic!("expected unsupported sysroot error, got {other:?}"),
        }
    }
}
