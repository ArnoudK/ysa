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
pub use ysa_sema::normalize_path;
