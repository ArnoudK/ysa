//! Typed executable startup and shared-library metadata policy.

use std::path::Path;
use ysa_target::{Target, TargetOs};

use crate::{
    config::resolve_project_if_present,
    entry::{freestanding_start, validate_freestanding_entry, validate_native_entry},
    native_link::{shared_library_soname, validate_dynamic_linker},
    source::normalize_path,
    types::{LinkMode, NativeBuildError, NativeBuildOptions, NativeLibraryKind, NativeLinkOptions},
};

use super::StartupMode;

#[derive(Clone, Copy)]
pub(super) struct ExecutableStartup<'a> {
    pub(super) mode: StartupMode,
    pub(super) dynamic_linker: Option<&'a Path>,
}

pub(super) fn resolve_executable_startup<'a>(
    main_mir: &ysa_mir::MirModule,
    options: &NativeBuildOptions,
    link: &'a NativeLinkOptions,
) -> Result<ExecutableStartup<'a>, NativeBuildError> {
    if options.link.soname.is_some() {
        return Err(NativeBuildError::Config(
            "soname is supported only for shared-library output".to_string(),
        ));
    }
    if options.link.dynamic_linker.is_some() && options.link_mode != LinkMode::Kernel {
        return Err(NativeBuildError::Config(
            "a custom dynamic linker requires kernel-direct linkage (`--nolibc`)".to_string(),
        ));
    }
    if options.target.os() != TargetOs::Linux && options.link_mode == LinkMode::Kernel {
        return Err(NativeBuildError::Unsupported(
            "kernel-direct startup is supported only on Linux".to_string(),
        ));
    }
    let mode = if let Some(start) = freestanding_start(main_mir) {
        if options.target.os() != TargetOs::Linux {
            return Err(NativeBuildError::Unsupported(
                "freestanding `_start` is supported only on Linux".to_string(),
            ));
        }
        validate_freestanding_entry(start)?;
        StartupMode::Freestanding
    } else {
        validate_native_entry(main_mir)?;
        if options.link_mode == LinkMode::Kernel {
            StartupMode::Kernel
        } else {
            StartupMode::Host
        }
    };
    let dynamic_linker = if options.link_mode == LinkMode::Kernel {
        link.dynamic_linker.as_deref()
    } else {
        None
    };
    if mode == StartupMode::Freestanding && dynamic_linker.is_some() {
        return Err(NativeBuildError::Config(
            "a custom dynamic linker cannot be combined with an exported `_start`".to_string(),
        ));
    }
    if mode == StartupMode::Kernel
        && let Some(dynamic_linker) = dynamic_linker
    {
        validate_dynamic_linker(dynamic_linker)?;
    }
    Ok(ExecutableStartup {
        mode,
        dynamic_linker,
    })
}

pub(super) fn validate_native_library_options(
    kind: NativeLibraryKind,
    options: &NativeBuildOptions,
) -> Result<(), NativeBuildError> {
    if options.link_mode == LinkMode::Kernel {
        return Err(NativeBuildError::Unsupported(
            "kernel-direct linkage is only supported for executables".to_string(),
        ));
    }
    if options.link.dynamic_linker.is_some() {
        return Err(NativeBuildError::Config(
            "a custom dynamic linker is supported only for kernel-direct executables".to_string(),
        ));
    }
    if options.link.soname.is_some() && !matches!(kind, NativeLibraryKind::Shared) {
        return Err(NativeBuildError::Config(
            "soname is supported only for shared-library output".to_string(),
        ));
    }
    Ok(())
}

pub(super) fn resolve_library_soname(
    input_path: &str,
    kind: NativeLibraryKind,
    link: &NativeLinkOptions,
    output_path: &Path,
    target: Target,
) -> Result<Option<String>, NativeBuildError> {
    if !matches!(kind, NativeLibraryKind::Shared) {
        return Ok(None);
    }
    let project_soname = configured_project_library_soname(input_path)?;
    if target.os() != TargetOs::Linux {
        if link.soname.is_some() || project_soname.is_some() {
            return Err(NativeBuildError::Config(
                "soname is supported only for ELF shared libraries".to_string(),
            ));
        }
        return Ok(None);
    }
    shared_library_soname(
        output_path,
        link.soname.as_deref().or(project_soname.as_deref()),
    )
    .map(Some)
}

fn configured_project_library_soname(input_path: &str) -> Result<Option<String>, NativeBuildError> {
    let Some(project) = resolve_project_if_present(Path::new(input_path))? else {
        return Ok(None);
    };
    let Some(library) = project.library else {
        return Ok(None);
    };
    if normalize_path(&library.path) == normalize_path(Path::new(input_path)) {
        Ok(library.soname)
    } else {
        Ok(None)
    }
}
