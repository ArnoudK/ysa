pub(crate) use std::{fmt::Debug, fs, path::PathBuf, process::Command, sync::Arc};

pub(crate) use ysa_backend_llvm::{
    BackendError, BackendFailure, LlvmCodeModel, LlvmRelocationModel,
};
pub(crate) use ysa_target::Target;

pub(crate) use crate::{
    alloc_runtime_usage::module_uses_alloc_runtime,
    build::{
        build_defaults_for_input, build_native_executable, build_native_library,
        default_output_path, unique_temp_dir,
    },
    compile::compile_path,
    config::{
        load_project_config_for_input, merge_link_options, merge_llvm_options,
        merge_toolchain_options, resolve_project_manifest, target_config_key,
        write_project_lockfile,
    },
    native_validation::persist_backend_failure,
    toolchain::{
        host_target, host_target_for, parse_profile_name, parse_target_name, resolve_toolchain,
    },
    types::{
        BackendKind, BuildProfile, LinkMode, NativeBuildError, NativeBuildOptions,
        NativeLibraryKind, NativeLinkOptions, NativeLlvmOptions, NativeRunner,
        NativeToolchainOptions, ProjectLinkConfig, ProjectLlvmConfig, ProjectRuntimeConfig,
        ProjectTargetConfig,
    },
};
pub(crate) use ysa_diagnostics::Span;
pub(crate) use ysa_mir::{
    BasicBlock, BasicBlockId, Constant, MirFunction, MirModule, Operand, Rvalue, SourceInfo,
    Statement, Terminator,
};
pub(crate) use ysa_sema::{AllocatorKind, CanonicalPath, ModuleKey, Type};

pub const NATIVE_E2E_TARGET_ENV: &str = "YSA_NATIVE_E2E_TARGET";
const NATIVE_C_UBSAN_ENV: &str = "YSA_NATIVE_C_UBSAN";

pub(crate) trait Required<T> {
    fn required(self) -> T;
}

impl<T> Required<T> for Option<T> {
    fn required(self) -> T {
        let Some(value) = self else {
            panic!("test expected a value");
        };
        value
    }
}

impl<T, E: Debug> Required<T> for Result<T, E> {
    fn required(self) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("test operation failed: {error:?}"),
        }
    }
}

pub fn function_path(path: &str) -> CanonicalPath {
    let mut segments = path.split("::");
    let module = segments
        .next()
        .unwrap_or_else(|| panic!("test function path `{path}` must include a module"));
    segments.fold(
        CanonicalPath::new(ModuleKey::SourcePath(module.into())),
        |path, segment| path.child(segment),
    )
}

pub fn native_e2e_target() -> Target {
    match std::env::var(NATIVE_E2E_TARGET_ENV) {
        Ok(value) => parse_target_name(&value)
            .unwrap_or_else(|| panic!("unknown {NATIVE_E2E_TARGET_ENV} value `{value}`")),
        Err(std::env::VarError::NotPresent) => host_target().required(),
        Err(std::env::VarError::NotUnicode(_)) => {
            panic!("{NATIVE_E2E_TARGET_ENV} must be valid unicode")
        }
    }
}

pub fn has_pkg_config_library(name: &str) -> bool {
    Command::new("pkg-config")
        .args(["--exists", name])
        .status()
        .is_ok_and(|status| status.success())
}

pub fn compile_c_object(source_path: &std::path::Path, object_path: &std::path::Path) {
    let target = native_e2e_target();
    let toolchain = resolve_toolchain(target, &NativeToolchainOptions::default()).required();
    let mut command = Command::new(toolchain.linker);
    if std::env::var_os(NATIVE_C_UBSAN_ENV).is_some() {
        match target {
            Target::LINUX_AARCH64 => {
                command.args(["-fsanitize=undefined", "-fsanitize-undefined-trap-on-error"]);
            }
            _ => {
                command.args([
                    "-fsanitize=undefined",
                    "-fsanitize-trap=undefined",
                    "-fno-sanitize-recover=all",
                ]);
            }
        }
    }
    let status = command
        .args([
            "-c",
            source_path.to_str().required(),
            "-o",
            object_path.to_str().required(),
        ])
        .status()
        .required();
    assert!(status.success(), "failed to compile {source_path:?}");
}

pub fn clang_command() -> Command {
    let mut command = Command::new("clang");
    if std::env::var_os(NATIVE_C_UBSAN_ENV).is_some() {
        command.args([
            "-fsanitize=undefined",
            "-fsanitize-trap=undefined",
            "-fno-sanitize-recover=all",
        ]);
    }
    command
}
