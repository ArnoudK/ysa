//! Native target parsing, host detection, linker discovery, and execution runners.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use ysa_backend_llvm::{ExecutionPlan, LlvmCodeModel, LlvmRelocationModel};
use ysa_target::Target;

use crate::types::{
    BackendKind, BuildProfile, NativeBuildError, NativeRunner, NativeToolchain,
    NativeToolchainOptions,
};

/// Performs the driver `host_target` operation.
///
/// # Errors
///
/// Returns an error when the compiler is running on an unsupported host.
pub fn host_target() -> Result<Target, NativeBuildError> {
    host_target_for(std::env::consts::ARCH, std::env::consts::OS)
}

/// Performs the driver `parse_target_name` operation.
#[must_use]
pub fn parse_target_name(value: &str) -> Option<Target> {
    match value {
        "x86_64-linux" => Some(Target::LINUX_X86_64),
        "aarch64-linux" => Some(Target::LINUX_AARCH64),
        _ => None,
    }
}

/// Performs the driver `parse_backend_name` operation.
#[must_use]
pub fn parse_backend_name(value: &str) -> Option<BackendKind> {
    match value {
        "llvm" => Some(BackendKind::Llvm),
        _ => None,
    }
}

/// Performs the driver `parse_profile_name` operation.
#[must_use]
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
    let linker = default_linker_for_target(target);
    let sysroot = match discover_default_sysroot(target) {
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
    })
}

fn default_linker_for_target(target: Target) -> PathBuf {
    match target {
        Target::LINUX_AARCH64 => PathBuf::from("aarch64-linux-gnu-gcc"),
        _ => PathBuf::from("clang"),
    }
}

fn discover_default_sysroot(target: Target) -> Option<PathBuf> {
    match target {
        Target::LINUX_AARCH64 => discover_aarch64_linux_sysroot(),
        _ => None,
    }
}

fn discover_aarch64_linux_sysroot() -> Option<PathBuf> {
    let gcc_sysroot = Command::new("aarch64-linux-gnu-gcc")
        .arg("-print-sysroot")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_dir());
    if gcc_sysroot.is_some() {
        return gcc_sysroot;
    }

    ["/usr/aarch64-linux-gnu", "/usr/aarch64-linux-gnu/libc"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_dir())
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
        Target::LINUX_AARCH64 => {
            let Some(sysroot) = sysroot else {
                return Err(NativeBuildError::Unsupported(format!(
                    "toolchain for `{}` requires a discoverable aarch64 Linux runtime; install the target toolchain or use a compiler bundle that contains it",
                    target.name()
                )));
            };
            Ok(NativeRunner::Command {
                program: "qemu-aarch64".to_string(),
                args: vec!["-L".to_string(), sysroot.to_string_lossy().into_owned()],
            })
        }
        _ => Err(NativeBuildError::Unsupported(format!(
            "native toolchain for `{}` is not supported yet",
            target.name()
        ))),
    }
}

pub(crate) fn build_execution_plan(
    toolchain: &NativeToolchain,
    executable_path: &Path,
) -> ExecutionPlan {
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

pub(crate) fn native_target_triple(target: Target) -> Result<&'static str, NativeBuildError> {
    target.llvm_triple().ok_or_else(|| {
        NativeBuildError::Unsupported(format!(
            "target `{}` does not support native code generation",
            target.name()
        ))
    })
}
