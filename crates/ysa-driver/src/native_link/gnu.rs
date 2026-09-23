//! Linker-driver commands shared by GNU ELF and MinGW PE toolchains.

use super::{
    NativeLinkInputs, kernel_gc_linker_script, native_linker_command, run_native_output_command,
};
use crate::types::{NativeBuildError, NativeToolchain};
use std::path::{Path, PathBuf};
use ysa_target::TargetOs;

pub(crate) fn link_shared_library(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    link_inputs: &NativeLinkInputs,
    runtime_archive: Option<&Path>,
    soname: Option<&str>,
    output_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = native_linker_command(toolchain)?;
    command.arg("-shared");
    if let Some(soname) = soname {
        command
            .arg("-Xlinker")
            .arg("-soname")
            .arg("-Xlinker")
            .arg(soname);
    }
    if toolchain.target.os() == TargetOs::Windows {
        command.arg("-Wl,--exclude-all-symbols");
        command
            .arg("-Xlinker")
            .arg("--out-implib")
            .arg("-Xlinker")
            .arg(output_path.with_extension("dll.a"));
    }
    command
        .args(object_paths)
        .args(&link_inputs.object_files)
        .args(&link_inputs.library_files);
    if let Some(runtime_archive) = runtime_archive {
        command.arg(runtime_archive);
        link_runtime_dependencies(&mut command, toolchain.target);
    }
    for library in &link_inputs.system_libraries {
        command.arg(format!("-l{library}"));
    }
    command.arg("-o").arg(output_path);
    run_native_output_command(&mut command)
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum NativeExecutableLink<'a> {
    Hosted { shim_path: &'a Path },
    StaticOwnedStartup,
    DynamicOwnedStartup { dynamic_linker: &'a Path },
}

pub(crate) fn link_native_executable(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    link_inputs: &NativeLinkInputs,
    gc_runtime_archive: Option<&Path>,
    link: NativeExecutableLink<'_>,
    executable_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = native_linker_command(toolchain)?;
    if matches!(toolchain.target.os(), TargetOs::Linux)
        && !matches!(link, NativeExecutableLink::DynamicOwnedStartup { .. })
    {
        command.arg("-no-pie");
    }
    match link {
        NativeExecutableLink::Hosted { shim_path } => {
            command.arg(shim_path);
        }
        NativeExecutableLink::StaticOwnedStartup => {
            command
                .arg("-nostdlib")
                .arg("-static")
                .arg("-Xlinker")
                .arg("-e")
                .arg("-Xlinker")
                .arg("_start");
        }
        NativeExecutableLink::DynamicOwnedStartup { dynamic_linker } => {
            command
                .arg("-pie")
                .arg("-nostdlib")
                .arg("-Xlinker")
                .arg("-e")
                .arg("-Xlinker")
                .arg("_start")
                .arg("-Xlinker")
                .arg("--dynamic-linker")
                .arg("-Xlinker")
                .arg(dynamic_linker);
        }
    }
    command
        .args(object_paths)
        .args(&link_inputs.object_files)
        .args(&link_inputs.library_files);
    if let Some(gc_runtime_archive) = gc_runtime_archive {
        command.arg(gc_runtime_archive);
        link_runtime_dependencies(&mut command, toolchain.target);
    }
    if !matches!(link, NativeExecutableLink::Hosted { .. }) && gc_runtime_archive.is_some() {
        command.arg("-Wl,-T").arg(kernel_gc_linker_script()?);
    }
    for library in &link_inputs.system_libraries {
        command.arg(format!("-l{library}"));
    }
    command.arg("-o").arg(executable_path);
    run_native_output_command(&mut command)
}

fn link_runtime_dependencies(command: &mut std::process::Command, target: ysa_target::Target) {
    if target.os() == TargetOs::Windows {
        // Native dependencies reported by rustc for the Windows GNU static runtime.
        command.args([
            "-lkernel32",
            "-lntdll",
            "-luserenv",
            "-lws2_32",
            "-ldbghelp",
            "-lbcrypt",
        ]);
    }
}
