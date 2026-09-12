//! Shared build-script evaluation, project discovery, and dependency resolution.
mod build_script;
mod checks;
mod config;
mod error;
mod graph;
mod model;
mod paths;
pub use config::{
    resolve_project, resolve_project_if_present, resolve_project_in, write_project_lockfile,
};
pub use error::ProjectError;
pub use model::*;
use std::path::{Component, Path, PathBuf};
/// Normalizes source paths without requiring files to exist.
#[must_use]
pub fn normalize_path(path: &Path) -> String {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let trailing_component = normalized.components().next_back();
                match trailing_component {
                    Some(Component::Normal(_)) => {
                        normalized.pop();
                    }
                    Some(Component::ParentDir) | None if !normalized.has_root() => {
                        normalized.push("..");
                    }
                    Some(
                        Component::Prefix(_)
                        | Component::RootDir
                        | Component::CurDir
                        | Component::ParentDir,
                    )
                    | None => {}
                }
            }
            Component::Normal(part) => normalized.push(part),
            Component::RootDir => normalized.push("/"),
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}
