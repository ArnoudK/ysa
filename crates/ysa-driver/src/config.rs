use std::{
    fs,
    path::{Path, PathBuf},
};

use ysa_backend_llvm::{LlvmCodeModel, LlvmRelocationModel};
use ysa_target::Target;

use crate::types::{
    NativeBuildError, NativeLlvmOptions, NativeToolchainOptions, PROJECT_CONFIG_FILE,
    ProjectConfigFile, ProjectTargetConfig,
};

pub(crate) fn load_project_config_for_input(
    input_path: &str,
) -> Result<Option<ProjectConfigFile>, NativeBuildError> {
    let Some(config_path) = find_project_config_path(Path::new(input_path)) else {
        return Ok(None);
    };
    let source = fs::read_to_string(&config_path)?;
    let mut config = toml::from_str::<ProjectConfigFile>(&source).map_err(|error| {
        NativeBuildError::Config(format!(
            "failed to parse {}: {error}",
            config_path.display()
        ))
    })?;
    normalize_project_config_paths(
        config_path.parent().unwrap_or_else(|| Path::new(".")),
        &mut config,
    );
    Ok(Some(config))
}

fn normalize_project_config_paths(base_dir: &Path, config: &mut ProjectConfigFile) {
    for target in config.targets.values_mut() {
        if let Some(linker) = &mut target.link.linker
            && linker.is_relative()
        {
            *linker = base_dir.join(&*linker);
        }
        if let Some(sysroot) = &mut target.link.sysroot
            && sysroot.is_relative()
        {
            *sysroot = base_dir.join(&*sysroot);
        }
    }
}

fn find_project_config_path(input_path: &Path) -> Option<PathBuf> {
    let mut dir = input_path.parent().unwrap_or_else(|| Path::new("."));
    loop {
        let candidate = dir.join(PROJECT_CONFIG_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
        let Some(parent) = dir.parent() else {
            return None;
        };
        dir = parent;
    }
}

pub(crate) fn target_config_key(target: Target) -> &'static str {
    match target {
        Target::LINUX_X86_64 => "x86_64-linux",
        Target::LINUX_AARCH64 => "aarch64-linux",
        _ => panic!("target `{target:?}` does not have a native project config key"),
    }
}

pub(crate) fn merge_toolchain_options(
    project: Option<&ProjectTargetConfig>,
    cli: &NativeToolchainOptions,
) -> NativeToolchainOptions {
    NativeToolchainOptions {
        linker: cli
            .linker
            .clone()
            .or_else(|| project.and_then(|config| config.link.linker.clone())),
        sysroot: cli
            .sysroot
            .clone()
            .or_else(|| project.and_then(|config| config.link.sysroot.clone())),
        runner: cli
            .runner
            .clone()
            .or_else(|| project.and_then(|config| config.runtime.runner.clone())),
        link_args: if cli.link_args.is_empty() {
            project
                .map(|config| config.link.args.clone())
                .unwrap_or_default()
        } else {
            cli.link_args.clone()
        },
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
                crate::build::parse_llvm_relocation_model_name(value).ok_or_else(|| {
                    NativeBuildError::Config(format!("unknown llvm.relocation_model `{value}`"))
                })?,
            ),
            None => None,
        },
    };
    let code_model = match cli.code_model {
        Some(value) => Some(value),
        None => match project_llvm.and_then(|config| config.code_model.as_deref()) {
            Some(value) => Some(crate::build::parse_llvm_code_model_name(value).ok_or_else(
                || NativeBuildError::Config(format!("unknown llvm.code_model `{value}`")),
            )?),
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
