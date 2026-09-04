use std::{
    collections::{BTreeMap, HashMap},
    fmt, io,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use serde::Deserialize;
use ysa_backend_llvm::{
    BackendError, BackendFailure, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel,
};
use ysa_db::{Database, SourceId};
use ysa_diagnostics::{Diagnostic, SourceFile, Span};
use ysa_mir::{MirModule, MirStats};
use ysa_sema::TypedModule;
use ysa_syntax::ModuleSyntax;
use ysa_target::Target;

use crate::alloc_metrics::AllocationMetrics;

/// Driver constant `PROJECT_CONFIG_FILE`.
pub const PROJECT_CONFIG_FILE: &str = "ysa.toml";
/// Project dependency lockfile name.
pub const PROJECT_LOCK_FILE: &str = "ysa.lock";

/// A validated YSA project and its source targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectManifest {
    /// Absolute or input-relative path to `ysa.toml`.
    pub manifest_path: PathBuf,
    /// Package name used for target defaults and dependency identity.
    pub package_name: String,
    /// Root directory containing the package's YSA sources.
    pub source_root: PathBuf,
    /// Directory containing isolated executable test cases.
    pub test_root: PathBuf,
    /// Executable targets in manifest order.
    pub executables: Vec<ProjectExecutable>,
    /// Optional library target.
    pub library: Option<ProjectLibrary>,
    /// Deterministically ordered, validated path dependencies.
    pub dependencies: BTreeMap<String, ProjectDependency>,
}

/// A named executable target from a project manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectExecutable {
    /// Target name.
    pub name: String,
    /// Root source file.
    pub path: PathBuf,
}

/// A library target from a project manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectLibrary {
    /// Root source file.
    pub path: PathBuf,
    /// Optional ELF shared-object identity.
    pub soname: Option<String>,
}

/// A resolved local package dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDependency {
    /// Dependency package name declared by the dependency itself.
    pub package_name: String,
    /// Dependency manifest path.
    pub manifest_path: PathBuf,
    /// Root library source loaded by `@import`.
    pub library_path: PathBuf,
    /// Reproducible source recorded for this dependency.
    pub source: ProjectDependencySource,
}

/// Source of a resolved project dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectDependencySource {
    /// A manifest-relative local directory.
    Path {
        /// Path as declared in the root manifest.
        declared: PathBuf,
    },
    /// A Git repository pinned to an exact resolved commit.
    Git {
        /// Repository URL.
        url: String,
        /// Full commit identifier returned by Git.
        commit: String,
    },
}

/// Driver representation of `CompileOutput`.
pub struct CompileOutput {
    /// The `db` component.
    pub db: Database,
    /// The `source_id` component.
    pub source_id: SourceId,
    /// The `source_ids` component.
    pub source_ids: Vec<SourceId>,
    /// The `source` component.
    pub source: SourceFile,
    /// The `syntax` component.
    pub syntax: Arc<ModuleSyntax>,
    /// The `typed` component.
    pub typed: Arc<TypedModule>,
    /// The `mir` component.
    pub mir: Option<Arc<MirModule>>,
    /// The `metrics` component.
    pub metrics: CompileMetrics,
    /// The `diagnostics` component.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Driver representation of `CompileMetrics`.
pub struct CompileMetrics {
    /// The `mir_pipeline_duration` component.
    pub mir_pipeline_duration: Option<Duration>,
    /// The `mir_stats` component.
    pub mir_stats: Option<MirStats>,
    /// The `allocations` component.
    pub allocations: AllocationMetrics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Driver representation of `NativeBuildDefaults`.
pub struct NativeBuildDefaults {
    /// The `target` component.
    pub target: Target,
    /// The `backend` component.
    pub backend: BackendKind,
    /// The `profile` component.
    pub profile: BuildProfile,
}

/// Which startup and linkage an executable uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkMode {
    /// Link against the host C runtime through the generated entry shim.
    #[default]
    Libc,
    /// Call the kernel directly without libc or platform start files.
    Kernel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Typed native linker policy that does not expose arbitrary linker arguments.
pub struct NativeLinkOptions {
    /// Target-visible absolute ELF interpreter path for a kernel-direct executable.
    pub dynamic_linker: Option<PathBuf>,
    /// ELF shared-object identity. Shared outputs default to their output filename.
    pub soname: Option<String>,
}

#[derive(Clone, Debug)]
/// Driver representation of `NativeBuildOptions`.
pub struct NativeBuildOptions {
    /// The `target` component.
    pub target: Target,
    /// The `link_mode` component.
    pub link_mode: LinkMode,
    /// The `output_path` component.
    pub output_path: Option<PathBuf>,
    /// The `backend` component.
    pub backend: BackendKind,
    /// The `profile` component.
    pub profile: BuildProfile,
    /// The `llvm` component.
    pub llvm: NativeLlvmOptions,
    /// The `toolchain` component.
    pub toolchain: NativeToolchainOptions,
    /// The `link` component.
    pub link: NativeLinkOptions,
}

impl Default for NativeBuildOptions {
    fn default() -> Self {
        Self {
            target: crate::toolchain::host_target().unwrap_or_else(|error| {
                panic!("default native build options require a supported host: {error}")
            }),
            link_mode: LinkMode::Libc,
            output_path: None,
            backend: BackendKind::Llvm,
            profile: BuildProfile::Dev,
            llvm: NativeLlvmOptions::default(),
            toolchain: NativeToolchainOptions::default(),
            link: NativeLinkOptions::default(),
        }
    }
}

#[derive(Clone, Debug)]
/// Driver representation of `NativeBuildArtifact`.
pub struct NativeBuildArtifact {
    /// The `executable_path` component.
    pub executable_path: PathBuf,
    /// The `object_path` component.
    pub object_path: PathBuf,
    /// The `execution_plan` component.
    pub execution_plan: ExecutionPlan,
    /// The `metrics` component.
    pub metrics: NativeBuildMetrics,
}

/// Native non-executable output kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeLibraryKind {
    /// One relocatable object containing all compiled modules.
    Object,
    /// A static archive.
    Static,
    /// A shared object.
    Shared,
}

/// Result of building a native object or library target.
#[derive(Clone, Debug)]
pub struct NativeLibraryArtifact {
    /// Final object, archive, or shared-object path.
    pub output_path: PathBuf,
    /// Build metrics including object-cache reuse.
    pub metrics: NativeBuildMetrics,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Driver representation of `NativeBuildMetrics`.
pub struct NativeBuildMetrics {
    /// The `compile` component.
    pub compile: CompileMetrics,
    /// The `object_emission_duration` component.
    pub object_emission_duration: Duration,
    /// The `link_duration` component.
    pub link_duration: Duration,
    /// The `object_count` component.
    pub object_count: usize,
    /// Number of native objects reused from the content-addressed cache.
    pub object_cache_hits: usize,
}

#[derive(Clone, Debug, Default)]
/// Driver representation of `NativeRunOptions`.
pub struct NativeRunOptions {
    /// The `build` component.
    pub build: NativeBuildOptions,
    /// The `program_args` component.
    pub program_args: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Driver representation of `NativeLlvmOptions`.
pub struct NativeLlvmOptions {
    /// The `cpu` component.
    pub cpu: Option<String>,
    /// The `features` component.
    pub features: Vec<String>,
    /// The `reloc_model` component.
    pub reloc_model: Option<LlvmRelocationModel>,
    /// The `code_model` component.
    pub code_model: Option<LlvmCodeModel>,
}

#[derive(Clone, Debug, Default)]
/// Driver representation of `NativeToolchainOptions`.
pub struct NativeToolchainOptions {
    /// The `runner` component.
    pub runner: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Driver representation of `NativeToolchain`.
pub struct NativeToolchain {
    /// The `target` component.
    pub target: Target,
    /// The `linker` component.
    pub linker: PathBuf,
    /// The `sysroot` component.
    pub sysroot: Option<PathBuf>,
    /// The `runner` component.
    pub runner: NativeRunner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Driver alternatives for `BackendKind`.
pub enum BackendKind {
    /// The `Llvm` alternative.
    Llvm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Driver alternatives for `BuildProfile`.
pub enum BuildProfile {
    /// The `Dev` alternative.
    Dev,
    /// The `Release` alternative.
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Driver alternatives for `NativeRunner`.
pub enum NativeRunner {
    /// The `Direct` alternative.
    Direct,
    /// The `Command` alternative.
    Command {
        /// Runner executable.
        program: String,
        /// Arguments placed before the compiled program path.
        args: Vec<String>,
    },
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectConfigFile {
    pub(crate) package: Option<ProjectPackageConfig>,
    #[serde(default, rename = "executable")]
    pub(crate) executables: Vec<ProjectExecutableConfig>,
    pub(crate) library: Option<ProjectLibraryConfig>,
    #[serde(default)]
    pub(crate) dependencies: BTreeMap<String, ProjectDependencyConfig>,
    #[serde(default)]
    pub(crate) build: ProjectBuildConfig,
    #[serde(default)]
    pub(crate) targets: HashMap<String, ProjectTargetConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectPackageConfig {
    pub(crate) name: String,
    #[serde(default = "default_source_root")]
    pub(crate) source: PathBuf,
    #[serde(default = "default_test_root")]
    pub(crate) tests: PathBuf,
}

fn default_source_root() -> PathBuf {
    PathBuf::from("src")
}

fn default_test_root() -> PathBuf {
    PathBuf::from("tests")
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectExecutableConfig {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectLibraryConfig {
    pub(crate) path: PathBuf,
    pub(crate) soname: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDependencyConfig {
    pub(crate) path: Option<PathBuf>,
    pub(crate) git: Option<String>,
    pub(crate) rev: Option<String>,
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
    pub(crate) runtime: ProjectRuntimeConfig,
    #[serde(default)]
    pub(crate) llvm: ProjectLlvmConfig,
    #[serde(default)]
    pub(crate) link: ProjectLinkConfig,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectRuntimeConfig {
    pub(crate) runner: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectLinkConfig {
    pub(crate) dynamic_linker: Option<PathBuf>,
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
/// Driver alternatives for `NativeBuildError`.
pub enum NativeBuildError {
    /// The `Io` alternative.
    Io(io::Error),
    /// The `Diagnostics` alternative.
    Diagnostics(Vec<Diagnostic>),
    /// The `Backend` alternative.
    Backend {
        /// The `error` operand.
        error: BackendError,
        /// Source file associated with the backend failure, when known.
        source_path: Option<String>,
        /// Source range associated with the backend failure, when known.
        span: Option<Span>,
        /// The `llvm_ir_path` operand.
        llvm_ir_path: Option<PathBuf>,
        /// I/O error encountered while preserving failure LLVM IR, when any.
        llvm_ir_write_error: Option<io::Error>,
    },
    /// The `Config` alternative.
    Config(String),
    /// The `Unsupported` alternative.
    Unsupported(String),
    /// The `LinkFailed` alternative.
    LinkFailed {
        /// The `command` operand.
        command: String,
        /// The `stderr` operand.
        stderr: String,
    },
}

impl fmt::Display for NativeBuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Diagnostics(diagnostics) => {
                write!(formatter, "{} compiler diagnostic(s)", diagnostics.len())
            }
            Self::Backend { error, .. } => write!(formatter, "backend error: {error:?}"),
            Self::Config(message) => write!(formatter, "configuration error: {message}"),
            Self::Unsupported(message) => formatter.write_str(message),
            Self::LinkFailed { command, stderr } => {
                write!(formatter, "link command `{command}` failed: {stderr}")
            }
        }
    }
}

impl std::error::Error for NativeBuildError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Diagnostics(_)
            | Self::Backend { .. }
            | Self::Config(_)
            | Self::Unsupported(_)
            | Self::LinkFailed { .. } => None,
        }
    }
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
            source_path: value.source_path,
            span: value.span,
            llvm_ir_path: None,
            llvm_ir_write_error: None,
        }
    }
}
