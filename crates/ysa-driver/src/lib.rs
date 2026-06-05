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
    build_defaults_for_input, build_native_executable, compile_path, compile_text, host_target,
    parse_backend_name, parse_profile_name, parse_target_name,
};
pub use types::{
    BackendKind, BuildProfile, CompileMetrics, CompileOutput, NativeBuildArtifact,
    NativeBuildDefaults, NativeBuildError, NativeBuildMetrics, NativeBuildOptions,
    NativeLlvmOptions, NativeRunOptions, NativeRunner, NativeToolchain, NativeToolchainOptions,
};
