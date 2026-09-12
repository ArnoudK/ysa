//! Project paths and package names.
use super::ProjectError;
use std::path::{Path, PathBuf};
pub(super) fn relative_path(from: &Path, to: &Path) -> PathBuf {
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

pub(crate) fn validate_package_name(name: &str, manifest_path: &Path) -> Result<(), ProjectError> {
    let mut chars = name.chars();
    let valid_start = chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_');
    if !valid_start || !chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return Err(ProjectError::Config(format!(
            "invalid package or target name `{name}` in {}; use ASCII letters, digits, and underscores, starting with a letter or underscore",
            manifest_path.display()
        )));
    }
    Ok(())
}

pub(crate) fn default_package_name(name: &str, project_dir: &Path) -> String {
    if !name.is_empty() {
        return name.to_string();
    }
    project_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("project")
        .to_string()
}

pub(crate) fn resolve_source_root(project_dir: &Path, declared: &str) -> PathBuf {
    if declared.is_empty() {
        project_dir.join("src")
    } else {
        resolve_manifest_path(project_dir, Path::new(declared))
    }
}

pub(super) fn resolve_manifest_path(base_dir: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    };
    PathBuf::from(super::normalize_path(&joined))
}

pub(crate) fn resolve_source_path(source_root: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        source_root.join(path)
    };
    PathBuf::from(super::normalize_path(&joined))
}
