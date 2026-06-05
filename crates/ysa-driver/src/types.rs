use std::{collections::HashMap, io, path::PathBuf, sync::Arc, time::Duration};

use serde::Deserialize;
use ysa_backend_llvm::{
    BackendError, BackendFailure, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel,
};
use ysa_db::{Database, SourceId};
use ysa_diagnostics::{Diagnostic, SourceFile};
use ysa_mir::{MirModule, MirStats};
use ysa_sema::TypedModule;
use ysa_syntax::ModuleSyntax;
use ysa_target::Target;

use crate::alloc_metrics::AllocationMetrics;

pub const AARCH64_SYSROOT_ENV: &str = "YSA_AARCH64_LINUX_SYSROOT";
pub const PROJECT_CONFIG_FILE: &str = "ysa.toml";

pub struct CompileOutput {
    pub db: Database,
    pub source_id: SourceId,
    pub source_ids: Vec<SourceId>,
    pub source: SourceFile,
    pub syntax: Arc<ModuleSyntax>,
    pub typed: Arc<TypedModule>,
    pub mir: Option<Arc<MirModule>>,
    pub metrics: CompileMetrics,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompileMetrics {
    pub mir_pipeline_duration: Option<Duration>,
    pub mir_stats: Option<MirStats>,
    pub allocations: AllocationMetrics,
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
            target: crate::build::host_target().unwrap_or(Target::LINUX_X86_64),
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
    pub metrics: NativeBuildMetrics,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeBuildMetrics {
    pub compile: CompileMetrics,
    pub object_emission_duration: Duration,
    pub link_duration: Duration,
    pub object_count: usize,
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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectConfigFile {
    #[serde(default)]
    pub(crate) build: ProjectBuildConfig,
    #[serde(default)]
    pub(crate) targets: HashMap<String, ProjectTargetConfig>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectBuildConfig {
    pub(crate) default_target: Option<String>,
    pub(crate) backend: Option<String>,
    pub(crate) profile: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectTargetConfig {
    pub(crate) backend: Option<String>,
    #[serde(default)]
    pub(crate) link: ProjectLinkConfig,
    #[serde(default)]
    pub(crate) runtime: ProjectRuntimeConfig,
    #[serde(default)]
    pub(crate) llvm: ProjectLlvmConfig,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectLinkConfig {
    pub(crate) linker: Option<PathBuf>,
    pub(crate) sysroot: Option<PathBuf>,
    #[serde(default)]
    pub(crate) args: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectRuntimeConfig {
    pub(crate) runner: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectLlvmConfig {
    pub(crate) cpu: Option<String>,
    #[serde(default)]
    pub(crate) features: Vec<String>,
    pub(crate) relocation_model: Option<String>,
    pub(crate) code_model: Option<String>,
}

#[derive(Debug)]
pub enum NativeBuildError {
    Io(io::Error),
    Diagnostics(Vec<Diagnostic>),
    Backend {
        error: BackendError,
        llvm_ir_path: Option<PathBuf>,
    },
    Config(String),
    Unsupported(String),
    LinkFailed {
        command: String,
        stderr: String,
    },
}

impl From<io::Error> for NativeBuildError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<BackendFailure> for NativeBuildError {
    fn from(value: BackendFailure) -> Self {
        Self::Backend {
            error: value.error,
            llvm_ir_path: None,
        }
    }
}
