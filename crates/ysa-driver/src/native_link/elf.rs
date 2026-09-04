//! Typed ELF output metadata and executable startup linker policy.

use std::path::{Path, PathBuf};

use ysa_target::TargetOs;

use crate::types::{NativeBuildError, NativeToolchain};

use super::{
    NativeLinkInputs, kernel_gc_linker_script, native_linker_command, run_native_output_command,
};

pub(crate) fn shared_library_soname(
    output_path: &Path,
    configured: Option<&str>,
) -> Result<String, NativeBuildError> {
    let soname = match configured {
        Some(soname) => soname,
        None => output_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                NativeBuildError::Config(format!(
                    "shared output `{}` has no UTF-8 filename for its default soname",
                    output_path.display()
                ))
            })?,
    };
    if soname.is_empty()
        || soname == "."
        || soname == ".."
        || soname.contains('/')
        || soname.contains('\0')
    {
        return Err(NativeBuildError::Config(format!(
            "invalid shared-library soname `{soname}`; expected one non-empty filename"
        )));
    }
    Ok(soname.to_string())
}

pub(crate) fn validate_dynamic_linker(path: &Path) -> Result<(), NativeBuildError> {
    if !path.is_absolute() {
        return Err(NativeBuildError::Config(format!(
            "dynamic linker `{}` must be an absolute path in the target filesystem",
            path.display()
        )));
    }
    let value = path.to_str().ok_or_else(|| {
        NativeBuildError::Config(format!(
            "dynamic linker path `{}` must be valid UTF-8",
            path.display()
        ))
    })?;
    if value.contains('\0') {
        return Err(NativeBuildError::Config(
            "dynamic linker path cannot contain a null byte".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn link_shared_library(
    toolchain: &NativeToolchain,
    object_paths: &[PathBuf],
    link_inputs: &NativeLinkInputs,
    runtime_archive: Option<&Path>,
    soname: &str,
    output_path: &Path,
) -> Result<(), NativeBuildError> {
    let mut command = native_linker_command(toolchain)?;
    command
        .arg("-shared")
        .arg("-Xlinker")
        .arg("-soname")
        .arg("-Xlinker")
        .arg(soname)
        .args(object_paths)
        .args(&link_inputs.object_files)
        .args(&link_inputs.library_files);
    if let Some(runtime_archive) = runtime_archive {
        command.arg(runtime_archive);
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

#[cfg(test)]
mod tests {
    use super::{shared_library_soname, validate_dynamic_linker};
    use crate::types::NativeBuildError;
    use std::path::Path;

    #[test]
    fn shared_library_soname_defaults_to_output_filename() {
        let Ok(soname) = shared_library_soname(Path::new("out/libdemo.so.1.2"), None) else {
            panic!("default shared-library soname was rejected");
        };
        assert_eq!(soname, "libdemo.so.1.2");
    }

    #[test]
    fn linker_metadata_rejects_paths_where_target_filenames_are_required() {
        assert!(matches!(
            shared_library_soname(Path::new("out/libdemo.so"), Some("bad/libdemo.so")),
            Err(NativeBuildError::Config(message)) if message.contains("soname")
        ));
        assert!(matches!(
            validate_dynamic_linker(Path::new("lib/loader.so")),
            Err(NativeBuildError::Config(message)) if message.contains("absolute path")
        ));
    }
}
