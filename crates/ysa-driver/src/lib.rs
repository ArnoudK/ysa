//! High-level compiler driver, native build orchestration, and toolchain configuration.

/// Allocation instrumentation used by compiler metrics and tests.
pub mod alloc_metrics;
mod build;
mod config;
mod entry;
mod source;
mod types;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[global_allocator]
static TEST_ALLOCATOR: alloc_metrics::CountingAllocator<std::alloc::System> =
    alloc_metrics::CountingAllocator::new(std::alloc::System);

pub use build::{
    build_defaults_for_input, build_native_executable, build_native_executable_from_source,
    build_native_library, compile_path, compile_path_for_target, compile_text, host_target,
    parse_backend_name, parse_profile_name, parse_target_name,
};
pub use config::{resolve_project_manifest, write_project_lockfile};
pub use types::{
    BackendKind, BuildProfile, CompileMetrics, CompileOutput, NativeBuildArtifact,
    NativeBuildDefaults, NativeBuildError, NativeBuildMetrics, NativeBuildOptions,
    NativeLibraryArtifact, NativeLibraryKind, NativeLlvmOptions, NativeRunOptions, NativeRunner,
    NativeToolchain, NativeToolchainOptions, ProjectDependency, ProjectDependencySource,
    ProjectExecutable, ProjectLibrary, ProjectManifest,
};
