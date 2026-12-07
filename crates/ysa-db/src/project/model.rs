//! Evaluated project configuration.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

/// Driver constant `BUILD_SCRIPT_FILE`.
pub const BUILD_SCRIPT_FILE: &str = "build.ysa";
/// Project dependency lockfile name.
pub const PROJECT_LOCK_FILE: &str = "ysa.lock";

/// A validated YSA project and its source targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectManifest {
    /// Absolute path to `build.ysa`.
    pub script_path: PathBuf,
    /// Package name used for target defaults and dependency identity.
    pub package_name: String,
    /// Root directory containing the package's YSA sources.
    pub source_root: PathBuf,
    /// Directory containing isolated executable test cases.
    pub test_root: PathBuf,
    /// Executable targets in declaration order.
    pub executables: Vec<ProjectExecutable>,
    /// Optional library target.
    pub library: Option<ProjectLibrary>,
    /// Deterministically ordered, validated path dependencies.
    pub dependencies: BTreeMap<String, ProjectDependency>,
    /// Backend, profile, and per-target build configuration.
    pub build: ProjectBuildConfig,
}

impl ProjectManifest {
    /// Registers the project's own library and every dependency library as
    /// package roots, so their files are named `package:<alias>/…`.
    ///
    /// # Errors
    /// Returns a message when an alias already names a different library.
    pub fn register_packages(&self, roots: &mut ysa_sema::ModuleRoots) -> Result<(), String> {
        if let Some(library) = &self.library {
            roots.add_package(&self.package_name, &library.path)?;
        }
        for (alias, dependency) in &self.dependencies {
            roots.add_package(alias, &dependency.library_path)?;
        }
        Ok(())
    }
}

/// Build defaults and per-target configuration from the build script.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectBuildConfig {
    /// Target used when no `--target` flag is given.
    pub default_target: Option<String>,
    /// Backend name used when no `--backend` flag is given.
    pub backend: Option<String>,
    /// Profile used when no `--profile` or `--release` flag is given.
    pub profile: Option<String>,
    /// Per-target options keyed by target key.
    pub targets: HashMap<String, ProjectTargetConfig>,
    /// Dependency, source, and runtime checks for this project.
    pub checks: crate::BuildChecks,
}

/// Per-target backend and code generation configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectTargetConfig {
    /// Required backend name, when the target must not use the default.
    pub backend: Option<String>,
    /// Runtime command prefix used to run the built program.
    pub runtime: ProjectRuntimeConfig,
    /// LLVM code generation options.
    pub llvm: ProjectLlvmConfig,
    /// Linker policy options.
    pub link: ProjectLinkConfig,
}

/// Per-target runtime execution configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectRuntimeConfig {
    /// Command prefix placed before the built program path.
    pub runner: Option<Vec<String>>,
}

/// Per-target LLVM code generation configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectLlvmConfig {
    /// LLVM CPU name.
    pub cpu: Option<String>,
    /// LLVM target feature strings.
    pub features: Vec<String>,
    /// LLVM relocation model name.
    pub relocation_model: Option<String>,
    /// LLVM code model name.
    pub code_model: Option<String>,
}

/// Per-target linker policy configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectLinkConfig {
    /// Target-visible ELF interpreter for kernel-direct dynamic executables.
    pub dynamic_linker: Option<PathBuf>,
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
    /// Dependency build script path.
    pub script_path: PathBuf,
    /// Root library source loaded by `@import`.
    pub library_path: PathBuf,
    /// Reproducible source recorded for this dependency.
    pub source: ProjectDependencySource,
    /// Source limits declared by this dependency.
    pub checks: crate::BuildChecks,
}

/// Source of a resolved project dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectDependencySource {
    /// A build-script-relative local directory.
    Path {
        /// Path as declared in the root build script.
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
