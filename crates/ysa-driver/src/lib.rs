//! High-level compiler driver, native build orchestration, and toolchain configuration.

/// Allocation instrumentation used by compiler metrics and tests.
pub mod alloc_metrics;
mod alloc_runtime_usage;
mod build;
mod compile;
mod config;
mod entry;
mod native_link;
mod native_validation;
mod object_cache;
mod source;
mod toolchain;
mod types;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[global_allocator]
static TEST_ALLOCATOR: alloc_metrics::CountingAllocator<std::alloc::System> =
    alloc_metrics::CountingAllocator::new(std::alloc::System);

pub use build::{
    build_defaults_for_input, build_native_executable, build_native_executable_from_source,
    build_native_library,
};
pub use compile::{compile_path, compile_path_for_target, compile_text};
pub use config::{resolve_project_manifest, write_project_lockfile};
pub use toolchain::{host_target, parse_backend_name, parse_profile_name, parse_target_name};
pub use types::{
    BackendKind, BuildProfile, CompileMetrics, CompileOutput, LinkMode, NativeBuildArtifact,
    NativeBuildDefaults, NativeBuildError, NativeBuildMetrics, NativeBuildOptions,
    NativeLibraryArtifact, NativeLibraryKind, NativeLinkOptions, NativeLlvmOptions,
    NativeRunOptions, NativeRunner, NativeToolchain, NativeToolchainOptions, ProjectDependency,
    ProjectDependencySource, ProjectExecutable, ProjectLibrary, ProjectManifest,
};
