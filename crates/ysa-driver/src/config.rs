use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use ysa_backend_llvm::{LlvmCodeModel, LlvmRelocationModel};
use ysa_target::Target;

use crate::types::{
    NativeBuildError, NativeLinkOptions, NativeLlvmOptions, NativeToolchainOptions,
    PROJECT_CONFIG_FILE, PROJECT_LOCK_FILE, ProjectConfigFile, ProjectDependency,
    ProjectDependencyConfig, ProjectDependencySource, ProjectExecutable, ProjectLibrary,
    ProjectManifest, ProjectTargetConfig,
};

/// Loads and validates the project manifest nearest to a file or directory.
///
/// # Errors
///
/// Returns an error when no manifest exists, its schema is invalid, or a declared path
/// dependency cannot be loaded and validated.
pub fn resolve_project_manifest(input_path: &Path) -> Result<ProjectManifest, NativeBuildError> {
    let config_path = find_project_config_path(input_path).ok_or_else(|| {
        NativeBuildError::Config(format!(
            "no {PROJECT_CONFIG_FILE} found for `{}`; pass a .ysa file or run `ysa init`",
            input_path.display()
        ))
    })?;
    let source = fs::read_to_string(&config_path)?;
    let config = toml::from_str::<ProjectConfigFile>(&source).map_err(|error| {
        NativeBuildError::Config(format!(
            "failed to parse {}: {error}",
            config_path.display()
        ))
    })?;
    let base_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
    let package = config.package.ok_or_else(|| {
        NativeBuildError::Config(format!(
            "{} must contain a [package] table",
            config_path.display()
        ))
    })?;
    validate_package_name(&package.name, &config_path)?;
    let source_root = resolve_manifest_path(base_dir, &package.source);
    let test_root = resolve_manifest_path(base_dir, &package.tests);
    let executables = if config.executables.is_empty() {
        vec![ProjectExecutable {
            name: package.name.clone(),
            path: source_root.join("main.ysa"),
        }]
    } else {
        let mut names = std::collections::HashSet::new();
        let mut targets = Vec::with_capacity(config.executables.len());
        for target in config.executables {
            validate_package_name(&target.name, &config_path)?;
            if !names.insert(target.name.clone()) {
                return Err(NativeBuildError::Config(format!(
                    "duplicate executable target `{}` in {}",
                    target.name,
                    config_path.display()
                )));
            }
            targets.push(ProjectExecutable {
                name: target.name,
                path: resolve_source_path(&source_root, &target.path),
            });
        }
        targets
    };
    let library = config.library.map(|library| ProjectLibrary {
        path: resolve_source_path(&source_root, &library.path),
        soname: library.soname,
    });
    let dependencies = resolve_path_dependencies(config.dependencies, base_dir, &config_path)?;

    Ok(ProjectManifest {
        manifest_path: config_path,
        package_name: package.name,
        source_root,
        test_root,
        executables,
        library,
        dependencies,
    })
}

fn resolve_path_dependencies(
    configured: BTreeMap<String, ProjectDependencyConfig>,
    base_dir: &Path,
    config_path: &Path,
) -> Result<BTreeMap<String, ProjectDependency>, NativeBuildError> {
    let project_dir = config_path.parent().unwrap_or(base_dir);
    let mut dependencies = BTreeMap::new();
    let mut visiting = HashSet::from([config_path.to_path_buf()]);
    resolve_path_dependencies_into(
        configured,
        base_dir,
        project_dir,
        config_path,
        &mut visiting,
        &mut dependencies,
    )?;
    Ok(dependencies)
}

fn resolve_path_dependencies_into(
    configured: BTreeMap<String, ProjectDependencyConfig>,
    declaring_dir: &Path,
    project_dir: &Path,
    declaring_manifest: &Path,
    visiting: &mut HashSet<PathBuf>,
    dependencies: &mut BTreeMap<String, ProjectDependency>,
) -> Result<(), NativeBuildError> {
    for (alias, dependency) in configured {
        validate_package_name(&alias, declaring_manifest)?;
        let (dependency_dir, source) =
            resolve_dependency_source(&alias, dependency, declaring_dir, project_dir)?;
        let dependency_manifest_path = dependency_dir.join(PROJECT_CONFIG_FILE);
        if !visiting.insert(dependency_manifest_path.clone()) {
            return Err(NativeBuildError::Config(format!(
                "cyclic dependency through `{alias}` at {}",
                dependency_manifest_path.display()
            )));
        }
        let dependency_source = fs::read_to_string(&dependency_manifest_path).map_err(|error| {
            NativeBuildError::Config(format!(
                "cannot read dependency `{alias}` at {}: {error}",
                dependency_manifest_path.display()
            ))
        })?;
        let dependency_config =
            toml::from_str::<ProjectConfigFile>(&dependency_source).map_err(|error| {
                NativeBuildError::Config(format!(
                    "failed to parse dependency `{alias}` at {}: {error}",
                    dependency_manifest_path.display()
                ))
            })?;
        let dependency_package = dependency_config.package.ok_or_else(|| {
            NativeBuildError::Config(format!(
                "dependency `{alias}` at {} has no [package] table",
                dependency_manifest_path.display()
            ))
        })?;
        validate_package_name(&dependency_package.name, &dependency_manifest_path)?;
        let dependency_source_root =
            resolve_manifest_path(&dependency_dir, &dependency_package.source);
        let dependency_library = dependency_config.library.ok_or_else(|| {
            NativeBuildError::Config(format!(
                "dependency `{alias}` at {} must declare a [library] target",
                dependency_manifest_path.display()
            ))
        })?;
        let resolved = ProjectDependency {
            package_name: dependency_package.name,
            manifest_path: dependency_manifest_path.clone(),
            library_path: resolve_source_path(&dependency_source_root, &dependency_library.path),
            source,
        };
        if let Some(existing) = dependencies.get(&alias) {
            if existing.manifest_path != resolved.manifest_path {
                return Err(NativeBuildError::Config(format!(
                    "dependency alias `{alias}` resolves to both {} and {}; aliases must identify one package throughout the graph",
                    existing.manifest_path.display(),
                    resolved.manifest_path.display()
                )));
            }
        } else {
            dependencies.insert(alias, resolved);
        }
        resolve_path_dependencies_into(
            dependency_config.dependencies,
            &dependency_dir,
            project_dir,
            &dependency_manifest_path,
            visiting,
            dependencies,
        )?;
        visiting.remove(&dependency_manifest_path);
    }
    Ok(())
}

fn resolve_dependency_source(
    alias: &str,
    dependency: ProjectDependencyConfig,
    declaring_dir: &Path,
    project_dir: &Path,
) -> Result<(PathBuf, ProjectDependencySource), NativeBuildError> {
    match (dependency.path, dependency.git, dependency.rev) {
        (Some(path), None, None) => {
            let resolved = resolve_manifest_path(declaring_dir, &path);
            Ok((
                resolved.clone(),
                ProjectDependencySource::Path {
                    declared: relative_path(project_dir, &resolved),
                },
            ))
        }
        (None, Some(url), Some(revision)) => {
            if !is_git_commit_id(&revision) {
                return Err(NativeBuildError::Config(format!(
                    "Git dependency `{alias}` rev must be a full 40- or 64-digit commit id"
                )));
            }
            let checkout = git_dependency_checkout(project_dir, alias, &url, &revision)?;
            let commit = git_output(&checkout, ["rev-parse", "HEAD"])?;
            Ok((checkout, ProjectDependencySource::Git { url, commit }))
        }
        (None, Some(_), None) => Err(NativeBuildError::Config(format!(
            "Git dependency `{alias}` must specify an exact `rev`"
        ))),
        (None, None, Some(_)) => Err(NativeBuildError::Config(format!(
            "dependency `{alias}` specifies `rev` without `git`"
        ))),
        (None, None, None) => Err(NativeBuildError::Config(format!(
            "dependency `{alias}` must specify either `path` or `git` with `rev`"
        ))),
        _ => Err(NativeBuildError::Config(format!(
            "dependency `{alias}` cannot combine `path`, `git`, and `rev` sources"
        ))),
    }
}

fn is_git_commit_id(revision: &str) -> bool {
    matches!(revision.len(), 40 | 64) && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn git_dependency_checkout(
    project_dir: &Path,
    alias: &str,
    url: &str,
    revision: &str,
) -> Result<PathBuf, NativeBuildError> {
    let identity = format!("{url}\0{revision}");
    let checkout = project_dir
        .join(".ysa/dependencies")
        .join(format!("{alias}-{:016x}", stable_hash(identity.as_bytes())));
    if !checkout.exists() {
        let parent = checkout.parent().unwrap_or(project_dir);
        fs::create_dir_all(parent)?;
        let output = Command::new("git")
            .args(["clone", "--no-checkout", "--quiet", url])
            .arg(&checkout)
            .output()?;
        if !output.status.success() {
            return Err(git_command_error("clone", &output.stderr));
        }
        let output = Command::new("git")
            .arg("-C")
            .arg(&checkout)
            .args(["checkout", "--detach", "--quiet", revision])
            .output()?;
        if !output.status.success() {
            return Err(git_command_error("checkout", &output.stderr));
        }
    }
    let actual_remote = git_output(&checkout, ["remote", "get-url", "origin"])?;
    if actual_remote != url {
        return Err(NativeBuildError::Config(format!(
            "cached Git dependency `{alias}` has remote `{actual_remote}`, expected `{url}`; remove {} and retry",
            checkout.display()
        )));
    }
    let requested_commit = git_output(&checkout, ["rev-parse", revision])?;
    let actual_commit = git_output(&checkout, ["rev-parse", "HEAD"])?;
    if actual_commit != requested_commit {
        return Err(NativeBuildError::Config(format!(
            "cached Git dependency `{alias}` is at `{actual_commit}`, expected `{requested_commit}`; remove {} and retry",
            checkout.display()
        )));
    }
    Ok(checkout)
}

fn git_output<const N: usize>(
    checkout: &Path,
    args: [&str; N],
) -> Result<String, NativeBuildError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(git_command_error("query", &output.stderr));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_string())
        .map_err(|error| {
            NativeBuildError::Config(format!("Git returned non-UTF-8 output: {error}"))
        })
}

fn git_command_error(operation: &str, stderr: &[u8]) -> NativeBuildError {
    NativeBuildError::Config(format!(
        "Git {operation} failed: {}",
        String::from_utf8_lossy(stderr).trim()
    ))
}

fn stable_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

pub(crate) fn resolve_project_manifest_if_present(
    input_path: &Path,
) -> Result<Option<ProjectManifest>, NativeBuildError> {
    let Some(config_path) = find_project_config_path(input_path) else {
        return Ok(None);
    };
    resolve_project_manifest(&config_path).map(Some)
}

/// Writes the deterministic lockfile for a validated project.
///
/// The file is left untouched when its content is already current.
///
/// # Errors
///
/// Returns an I/O error when the lockfile cannot be read or written.
pub fn write_project_lockfile(project: &ProjectManifest) -> Result<PathBuf, NativeBuildError> {
    let project_dir = project
        .manifest_path
        .parent()
        .unwrap_or_else(|| Path::new("."));
    let lock_path = project_dir.join(PROJECT_LOCK_FILE);
    let mut content = String::from("# Generated by YSA. Do not edit.\nversion = 1\n");
    for (alias, dependency) in &project.dependencies {
        let dependency_dir = dependency
            .manifest_path
            .parent()
            .unwrap_or_else(|| Path::new("."));
        content.push_str("\n[[package]]\n");
        writeln!(&mut content, "alias = \"{}\"", escape_toml_string(alias))
            .map_err(lockfile_format_error)?;
        writeln!(
            &mut content,
            "name = \"{}\"",
            escape_toml_string(&dependency.package_name)
        )
        .map_err(lockfile_format_error)?;
        match &dependency.source {
            ProjectDependencySource::Path { declared } => {
                writeln!(
                    &mut content,
                    "path = \"{}\"",
                    escape_toml_string(&declared.to_string_lossy().replace('\\', "/"))
                )
                .map_err(lockfile_format_error)?;
            }
            ProjectDependencySource::Git { url, commit } => {
                writeln!(&mut content, "git = \"{}\"", escape_toml_string(url))
                    .map_err(lockfile_format_error)?;
                writeln!(&mut content, "commit = \"{}\"", escape_toml_string(commit))
                    .map_err(lockfile_format_error)?;
            }
        }
        let library = relative_path(dependency_dir, &dependency.library_path);
        writeln!(
            &mut content,
            "library = \"{}\"",
            escape_toml_string(&library.to_string_lossy().replace('\\', "/"))
        )
        .map_err(lockfile_format_error)?;
    }
    if fs::read_to_string(&lock_path).ok().as_deref() != Some(content.as_str()) {
        fs::write(&lock_path, content)?;
    }
    Ok(lock_path)
}

fn lockfile_format_error(error: std::fmt::Error) -> NativeBuildError {
    NativeBuildError::Config(format!("failed to format project lockfile: {error}"))
}

fn escape_toml_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_components = from.components().collect::<Vec<_>>();
    let to_components = to.components().collect::<Vec<_>>();
    let common = from_components
        .iter()
        .zip(&to_components)
        .take_while(|(left, right)| left == right)
        .count();
    let mut relative = PathBuf::new();
    for _ in common..from_components.len() {
        relative.push("..");
    }
    for component in &to_components[common..] {
        relative.push(component.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    relative
}

fn validate_package_name(name: &str, manifest_path: &Path) -> Result<(), NativeBuildError> {
    let mut chars = name.chars();
    let valid_start = chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_');
    if !valid_start || !chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return Err(NativeBuildError::Config(format!(
            "invalid package or target name `{name}` in {}; use ASCII letters, digits, and underscores, starting with a letter or underscore",
            manifest_path.display()
        )));
    }
    Ok(())
}

fn resolve_manifest_path(base_dir: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    };
    PathBuf::from(crate::source::normalize_path(&joined))
}

fn resolve_source_path(source_root: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        source_root.join(path)
    };
    PathBuf::from(crate::source::normalize_path(&joined))
}

pub(crate) fn load_project_config_for_input(
    input_path: &str,
) -> Result<Option<ProjectConfigFile>, NativeBuildError> {
    let Some(config_path) = find_project_config_path(Path::new(input_path)) else {
        return Ok(None);
    };
    let source = fs::read_to_string(&config_path)?;
    let config = toml::from_str::<ProjectConfigFile>(&source).map_err(|error| {
        NativeBuildError::Config(format!(
            "failed to parse {}: {error}",
            config_path.display()
        ))
    })?;
    Ok(Some(config))
}

fn find_project_config_path(input_path: &Path) -> Option<PathBuf> {
    if input_path
        .file_name()
        .is_some_and(|name| name == PROJECT_CONFIG_FILE)
    {
        return input_path.is_file().then(|| input_path.to_path_buf());
    }
    let mut dir = if input_path.is_dir() {
        input_path
    } else {
        input_path.parent().unwrap_or_else(|| Path::new("."))
    };
    loop {
        let candidate = dir.join(PROJECT_CONFIG_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
        let parent = dir.parent()?;
        dir = parent;
    }
}

pub(crate) fn target_config_key(target: Target) -> Result<&'static str, NativeBuildError> {
    match target {
        Target::LINUX_X86_64 => Ok("x86_64-linux"),
        Target::LINUX_AARCH64 => Ok("aarch64-linux"),
        _ => Err(NativeBuildError::Unsupported(format!(
            "target `{target:?}` does not have a native project configuration"
        ))),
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
