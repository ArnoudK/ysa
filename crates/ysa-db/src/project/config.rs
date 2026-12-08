use std::{
    collections::{BTreeMap, HashSet},
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use super::{
    BUILD_SCRIPT_FILE, PROJECT_LOCK_FILE, ProjectBuildConfig, ProjectDependency,
    ProjectDependencySource, ProjectError, ProjectExecutable, ProjectManifest,
    build_script::{
        BuildGraph, effective_package_name, evaluate_build_graph, find_build_script_path,
        resolve_dependency_project,
    },
};
use crate::Database;

/// Loads and validates the project nearest to a file or directory.
///
/// A project is governed by its root `build.ysa`; projects without a build
/// script use the default graph (package named after its directory, sources in
/// `src`, one executable at `src/main.ysa`).
///
/// # Errors
///
/// Returns an error when the script fails to evaluate or a declared dependency
/// cannot be loaded and validated.
pub fn resolve_project(input_path: &Path) -> Result<ProjectManifest, ProjectError> {
    let mut db = Database::new();
    resolve_project_in(&mut db, input_path)
}

/// Resolves a project using existing source buffers.
///
/// # Errors
/// Returns located script errors or dependency-loading errors.
pub fn resolve_project_in(
    db: &mut Database,
    input_path: &Path,
) -> Result<ProjectManifest, ProjectError> {
    let Some(script_path) = find_build_script_path(db, input_path)? else {
        return default_project_manifest(input_path);
    };
    resolve_project_script(db, &script_path)
}

/// Loads the project for an input when it has a build script.
///
/// Returns `None` when the input is not governed by a build script; the caller
/// then applies the default project layout.
///
/// # Errors
///
/// Returns the same errors as [`resolve_project`] when a script exists.
pub fn resolve_project_if_present(
    input_path: &Path,
) -> Result<Option<ProjectManifest>, ProjectError> {
    let db = &mut Database::new();
    let Some(script_path) = find_build_script_path(db, input_path)? else {
        return Ok(None);
    };
    resolve_project_script(db, &script_path).map(Some)
}

fn resolve_project_script(
    db: &mut Database,
    script_path: &Path,
) -> Result<ProjectManifest, ProjectError> {
    let graph = evaluate_build_graph(db, script_path, false)?;
    assemble_project(db, script_path, &graph)
}

/// Returns the default project layout for an input without a build script.
///
/// The package is named after the nearest existing directory and owns one
/// executable at `<source>/main.ysa`. The script path names the expected
/// `build.ysa` location, even though the file does not exist.
fn default_project_manifest(input_path: &Path) -> Result<ProjectManifest, ProjectError> {
    let input_path = std::path::absolute(input_path)?;
    let directory = if input_path.is_dir() {
        input_path
    } else {
        input_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    };
    let directory = PathBuf::from(super::normalize_path(&directory));
    let package_name = default_package_name("", &directory);
    validate_package_name(&package_name, &directory)?;
    let source_root = resolve_source_root(&directory, "");
    let test_root = resolve_source_root(&directory, "tests");
    Ok(ProjectManifest {
        script_path: directory.join(BUILD_SCRIPT_FILE),
        package_name: package_name.clone(),
        executables: vec![ProjectExecutable {
            name: package_name,
            path: source_root.join("main.ysa"),
        }],
        source_root,
        test_root,
        library: None,
        dependencies: BTreeMap::new(),
        build: ProjectBuildConfig::default(),
    })
}

fn assemble_project(
    db: &mut Database,
    script_path: &Path,
    graph: &BuildGraph,
) -> Result<ProjectManifest, ProjectError> {
    let project_dir = script_path.parent().unwrap_or_else(|| Path::new("."));
    let package_name = effective_package_name(graph, project_dir);
    validate_package_name(&package_name, script_path)?;
    let source_root = resolve_source_root(project_dir, &graph.source);
    let test_root = resolve_manifest_path(
        project_dir,
        Path::new(if graph.tests.is_empty() {
            "tests"
        } else {
            &graph.tests
        }),
    );
    let executables = graph
        .executables
        .iter()
        .map(|(name, path)| ProjectExecutable {
            name: name.clone(),
            path: resolve_source_path(&source_root, Path::new(path)),
        })
        .collect();
    let library = graph.resolved_library(&source_root);
    let dependencies = resolve_dependencies(db, graph, project_dir, script_path)?;
    Ok(ProjectManifest {
        script_path: script_path.to_path_buf(),
        package_name,
        source_root,
        test_root,
        executables,
        library,
        dependencies,
        build: graph.build_config(),
    })
}

fn resolve_dependencies(
    db: &mut Database,
    graph: &BuildGraph,
    project_dir: &Path,
    script_path: &Path,
) -> Result<BTreeMap<String, ProjectDependency>, ProjectError> {
    let mut visiting = HashSet::from([script_path.to_path_buf()]);
    let mut dependencies = BTreeMap::new();
    resolve_dependencies_into(
        db,
        graph,
        project_dir,
        project_dir,
        script_path,
        &mut visiting,
        &mut dependencies,
    )?;
    Ok(dependencies)
}

fn resolve_dependencies_into(
    db: &mut Database,
    graph: &BuildGraph,
    declaring_dir: &Path,
    project_dir: &Path,
    declaring_script: &Path,
    visiting: &mut HashSet<PathBuf>,
    dependencies: &mut BTreeMap<String, ProjectDependency>,
) -> Result<(), ProjectError> {
    for (alias, path, git, revision) in &graph.dependencies {
        validate_package_name(alias, declaring_script)?;
        let (dependency_dir, source) =
            resolve_dependency_source(alias, path, git, revision, declaring_dir, project_dir)?;
        let (resolved, dependency_graph) = resolve_dependency_project(
            db,
            alias,
            &dependency_dir,
            source,
            graph.checks.no_external_dependencies,
        )?;
        if !visiting.insert(resolved.script_path.clone()) {
            return Err(ProjectError::Config(format!(
                "cyclic dependency through `{alias}` at {}",
                resolved.script_path.display()
            )));
        }
        if let Some(existing) = dependencies.get(alias) {
            if existing.script_path != resolved.script_path {
                return Err(ProjectError::Config(format!(
                    "dependency alias `{alias}` resolves to both {} and {}; aliases must identify one package throughout the graph",
                    existing.script_path.display(),
                    resolved.script_path.display()
                )));
            }
        } else {
            dependencies.insert(alias.clone(), resolved.clone());
        }
        resolve_dependencies_into(
            db,
            &dependency_graph,
            &dependency_dir,
            project_dir,
            &resolved.script_path,
            visiting,
            dependencies,
        )?;
        visiting.remove(&resolved.script_path);
    }
    Ok(())
}

fn resolve_dependency_source(
    alias: &str,
    path: &str,
    git: &str,
    revision: &str,
    declaring_dir: &Path,
    project_dir: &Path,
) -> Result<(PathBuf, ProjectDependencySource), ProjectError> {
    let has_path = !path.is_empty();
    let has_git = !git.is_empty();
    let has_rev = !revision.is_empty();
    match (has_path, has_git, has_rev) {
        (true, false, false) => {
            let resolved = resolve_manifest_path(declaring_dir, Path::new(path));
            Ok((
                resolved.clone(),
                ProjectDependencySource::Path {
                    declared: relative_path(project_dir, &resolved),
                },
            ))
        }
        (false, true, true) => {
            if !is_git_commit_id(revision) {
                return Err(ProjectError::Config(format!(
                    "Git dependency `{alias}` rev must be a full 40- or 64-digit commit id"
                )));
            }
            let checkout = git_dependency_checkout(project_dir, alias, git, revision)?;
            let commit = git_output(&checkout, ["rev-parse", "HEAD"])?;
            Ok((
                checkout,
                ProjectDependencySource::Git {
                    url: git.to_string(),
                    commit,
                },
            ))
        }
        (false, true, false) => Err(ProjectError::Config(format!(
            "Git dependency `{alias}` must specify an exact `rev`"
        ))),
        (false, false, true) => Err(ProjectError::Config(format!(
            "dependency `{alias}` specifies `rev` without `git`"
        ))),
        (false, false, false) => Err(ProjectError::Config(format!(
            "dependency `{alias}` must specify either `path` or `git` with `rev`"
        ))),
        _ => Err(ProjectError::Config(format!(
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
) -> Result<PathBuf, ProjectError> {
    if url.starts_with('-') || url.to_ascii_lowercase().starts_with("ext::") {
        return Err(ProjectError::Config(format!(
            "Git dependency `{alias}` has an unsupported URL `{url}`"
        )));
    }
    let identity = format!("{url}\0{revision}");
    let parent = project_dir.join(".ysa/dependencies");
    let checkout = parent.join(format!("{alias}-{:016x}", stable_hash(identity.as_bytes())));
    if !checkout.exists() {
        fs::create_dir_all(&parent)?;
        let temporary = create_checkout_directory(&parent)?;
        let result = clone_dependency(&temporary, url, revision)
            .and_then(|()| validate_git_checkout(&temporary, alias, url, revision));
        if let Err(error) = result {
            fs::remove_dir_all(&temporary)?;
            return Err(error);
        }
        // Publish only a complete, validated checkout. Concurrent resolvers may
        // publish the same dependency first, in which case validate their copy.
        if let Err(error) = fs::rename(&temporary, &checkout) {
            fs::remove_dir_all(&temporary)?;
            if !checkout.exists() {
                return Err(error.into());
            }
        }
    }
    validate_git_checkout(&checkout, alias, url, revision)?;
    Ok(checkout)
}

fn create_checkout_directory(parent: &Path) -> Result<PathBuf, ProjectError> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            ProjectError::Config(format!("cannot create dependency checkout: {error}"))
        })?
        .as_nanos();
    for attempt in 0..100 {
        let directory = parent.join(format!(".clone-{}-{nonce}-{attempt}", std::process::id()));
        match fs::create_dir(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(ProjectError::Config(
        "cannot reserve a temporary dependency checkout directory".to_string(),
    ))
}

fn clone_dependency(checkout: &Path, url: &str, revision: &str) -> Result<(), ProjectError> {
    let output = Command::new("git")
        .args(["clone", "--no-checkout", "--quiet", "--", url])
        .arg(checkout)
        .output()?;
    if !output.status.success() {
        return Err(git_command_error("clone", &output.stderr));
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(["checkout", "--detach", "--quiet", revision])
        .output()?;
    if !output.status.success() {
        return Err(git_command_error("checkout", &output.stderr));
    }
    Ok(())
}

fn validate_git_checkout(
    checkout: &Path,
    alias: &str,
    url: &str,
    revision: &str,
) -> Result<(), ProjectError> {
    let actual_remote = git_output(checkout, ["remote", "get-url", "origin"])?;
    if actual_remote != url {
        return Err(ProjectError::Config(format!(
            "cached Git dependency `{alias}` has remote `{actual_remote}`, expected `{url}`; remove {} and retry",
            checkout.display()
        )));
    }
    let requested_commit = git_output(checkout, ["rev-parse", revision])?;
    let actual_commit = git_output(checkout, ["rev-parse", "HEAD"])?;
    if actual_commit != requested_commit {
        return Err(ProjectError::Config(format!(
            "cached Git dependency `{alias}` is at `{actual_commit}`, expected `{requested_commit}`; remove {} and retry",
            checkout.display()
        )));
    }
    Ok(())
}

fn git_output<const N: usize>(checkout: &Path, args: [&str; N]) -> Result<String, ProjectError> {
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
        .map_err(|error| ProjectError::Config(format!("Git returned non-UTF-8 output: {error}")))
}

fn git_command_error(operation: &str, stderr: &[u8]) -> ProjectError {
    ProjectError::Config(format!(
        "Git {operation} failed: {}",
        String::from_utf8_lossy(stderr).trim()
    ))
}

fn stable_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Writes the deterministic lockfile for a validated project and returns its path.
///
/// A project without a `build.ysa` declares no dependencies, so it has nothing
/// to lock and no file is written (`None`). The file is left untouched when its
/// content is already current.
///
/// # Errors
///
/// Returns an I/O error when the lockfile cannot be read or written.
pub fn write_project_lockfile(project: &ProjectManifest) -> Result<Option<PathBuf>, ProjectError> {
    if !project.script_path.is_file() {
        return Ok(None);
    }
    let project_dir = project
        .script_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let lock_path = project_dir.join(PROJECT_LOCK_FILE);
    let mut content = String::from("# Generated by YSA. Do not edit.\nversion = 1\n");
    for (alias, dependency) in &project.dependencies {
        let dependency_dir = dependency
            .script_path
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
    Ok(Some(lock_path))
}

fn lockfile_format_error(error: std::fmt::Error) -> ProjectError {
    ProjectError::Config(format!("failed to format project lockfile: {error}"))
}

fn escape_toml_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

use super::paths::{
    default_package_name, relative_path, resolve_manifest_path, resolve_source_path,
    resolve_source_root, validate_package_name,
};

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
