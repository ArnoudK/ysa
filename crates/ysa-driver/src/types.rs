use std::{fmt, io, path::PathBuf, sync::Arc, time::Duration};

use ysa_backend_llvm::{BackendError, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel};
use ysa_db::{Database, SourceId};
use ysa_diagnostics::{Diagnostic, SourceFile};
use ysa_mir::{MirModule, MirStats};
use ysa_sema::TypedModule;
use ysa_syntax::ModuleSyntax;
use ysa_target::Target;

use crate::{
    alloc_metrics::AllocationMetrics,
    source_diagnostic::{SourceDiagnostic, locate_in_database, locate_on_disk, render_all},
};

pub use ysa_db::project::{
    ProjectBuildConfig, ProjectDependency, ProjectDependencySource, ProjectExecutable,
    ProjectLibrary, ProjectManifest, ProjectTargetConfig,
};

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

impl CompileOutput {
    /// Pairs diagnostics produced by this compilation with the sources they point into.
    #[must_use]
    pub fn locate(&self, diagnostics: &[Diagnostic]) -> Vec<SourceDiagnostic> {
        locate_in_database(&self.db, self.source_id, diagnostics.to_vec())
    }

    /// Diagnostics in the `test` blocks of the program's own modules, which a
    /// build never analyzes; see [`Database::test_diagnostics`].
    #[must_use]
    pub fn test_diagnostics(&self) -> Vec<Diagnostic> {
        self.source_ids
            .iter()
            .filter(|source_id| ysa_sema::is_program_module(&self.db.source(**source_id).path))
            .flat_map(|source_id| self.db.test_diagnostics(*source_id))
            .filter(|diagnostic| !self.diagnostics.contains(diagnostic))
            .collect()
    }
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

pub use ysa_target::{BackendKind, BuildProfile};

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

#[derive(Debug)]
/// Driver alternatives for `NativeBuildError`.
pub enum NativeBuildError {
    /// The `Io` alternative.
    Io(io::Error),
    /// Located compiler, project, or native-validation diagnostics.
    Diagnostics(Vec<SourceDiagnostic>),
    /// The `Backend` alternative.
    Backend {
        /// The `error` operand.
        error: BackendError,
        /// The construct that failed to lower, when the backend attributed the failure to a
        /// source file or range.
        location: Option<Box<SourceDiagnostic>>,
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
            Self::Diagnostics(diagnostics) => formatter.write_str(&render_all(diagnostics)),
            Self::Backend {
                location: Some(location),
                ..
            } => formatter.write_str(&location.render()),
            Self::Backend {
                error,
                location: None,
                ..
            } => write!(formatter, "backend error: {error:?}"),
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

impl From<ysa_db::project::ProjectError> for NativeBuildError {
    fn from(error: ysa_db::project::ProjectError) -> Self {
        use ysa_db::project::ProjectError;
        match error {
            ProjectError::Config(message) => Self::Config(message),
            ProjectError::Diagnostics(diagnostics) => {
                Self::Diagnostics(locate_on_disk(diagnostics))
            }
            ProjectError::Io(error) => Self::Io(error),
            ProjectError::Unsupported(message) => Self::Unsupported(message),
        }
    }
}
