use crate::types::{
    NativeBuildError, NativeLinkOptions, NativeLlvmOptions, NativeToolchainOptions,
    ProjectManifest, ProjectTargetConfig,
};
use std::path::{Path, PathBuf};
use ysa_backend_llvm::{LlvmCodeModel, LlvmRelocationModel};
use ysa_target::Target;

/// Loads and validates the nearest project.
///
/// # Errors
/// Returns build-script or dependency errors.
pub fn resolve_project(path: &Path) -> Result<ProjectManifest, NativeBuildError> {
    ysa_db::project::resolve_project(path).map_err(Into::into)
}
pub(crate) fn resolve_project_if_present(
    path: &Path,
) -> Result<Option<ProjectManifest>, NativeBuildError> {
    ysa_db::project::resolve_project_if_present(path).map_err(Into::into)
}
/// Writes the project dependency lockfile.
///
/// # Errors
/// Returns an error when the lockfile cannot be written.
pub fn write_project_lockfile(project: &ProjectManifest) -> Result<PathBuf, NativeBuildError> {
    ysa_db::project::write_project_lockfile(project).map_err(Into::into)
}

pub(crate) fn target_config_key(target: Target) -> Result<&'static str, NativeBuildError> {
    if target.kind() == ysa_target::TargetKind::Native {
        Ok(target.config_name())
    } else {
        Err(NativeBuildError::Unsupported(format!(
            "target `{target:?}` does not have a native project configuration"
        )))
    }
}

pub(crate) fn merge_toolchain_options(
    project: Option<&ProjectTargetConfig>,
    cli: &NativeToolchainOptions,
) -> NativeToolchainOptions {
    NativeToolchainOptions {
        runner: cli
            .runner
            .clone()
            .or_else(|| project.and_then(|config| config.runtime.runner.clone())),
    }
}

pub(crate) fn merge_link_options(
    project: Option<&ProjectTargetConfig>,
    cli: &NativeLinkOptions,
) -> NativeLinkOptions {
    NativeLinkOptions {
        dynamic_linker: cli
            .dynamic_linker
            .clone()
            .or_else(|| project.and_then(|config| config.link.dynamic_linker.clone())),
        soname: cli.soname.clone(),
    }
}

pub(crate) fn merge_llvm_options(
    project: Option<&ProjectTargetConfig>,
    cli: &NativeLlvmOptions,
) -> Result<NativeLlvmOptions, NativeBuildError> {
    let project_llvm = project.map(|config| &config.llvm);
    let relocation_model = match cli.reloc_model {
        Some(value) => Some(value),
        None => match project_llvm.and_then(|config| config.relocation_model.as_deref()) {
            Some(value) => Some(
                crate::toolchain::parse_llvm_relocation_model_name(value).ok_or_else(|| {
                    NativeBuildError::Config(format!("unknown llvm.relocation_model `{value}`"))
                })?,
            ),
            None => None,
        },
    };
    let code_model = match cli.code_model {
        Some(value) => Some(value),
        None => match project_llvm.and_then(|config| config.code_model.as_deref()) {
            Some(value) => Some(
                crate::toolchain::parse_llvm_code_model_name(value).ok_or_else(|| {
                    NativeBuildError::Config(format!("unknown llvm.code_model `{value}`"))
                })?,
            ),
            None => None,
        },
    };

    Ok(NativeLlvmOptions {
        cpu: cli
            .cpu
            .clone()
            .or_else(|| project_llvm.and_then(|config| config.cpu.clone())),
        features: if cli.features.is_empty() {
            project_llvm
                .map(|config| config.features.clone())
                .unwrap_or_default()
        } else {
            cli.features.clone()
        },
        reloc_model: relocation_model,
        code_model,
    })
}

pub(crate) fn resolve_llvm_target_options(
    options: &NativeLlvmOptions,
) -> ysa_backend_llvm::LlvmTargetOptions {
    ysa_backend_llvm::LlvmTargetOptions {
        cpu: options.cpu.clone().unwrap_or_else(|| "generic".to_string()),
        features: options.features.clone(),
        reloc_model: options.reloc_model.unwrap_or(LlvmRelocationModel::Default),
        code_model: options.code_model.unwrap_or(LlvmCodeModel::Default),
    }
}
