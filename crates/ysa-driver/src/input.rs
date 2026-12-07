//! The root source of one command and the project that governs it.

use std::{borrow::Cow, path::Path, sync::Arc};

use crate::{
    source::normalize_path,
    types::{NativeBuildError, ProjectManifest},
};

/// The root source of one command together with the project that governs it.
///
/// A command resolves its project exactly once, when it creates its `BuildInput`. Every later
/// stage (build defaults, compilation, native link inputs, the object cache, and default output
/// paths) reads the project from here instead of evaluating `build.ysa` again.
#[derive(Clone, Debug)]
pub struct BuildInput {
    path: String,
    project: Option<Arc<ProjectManifest>>,
}

impl BuildInput {
    /// Resolves the project of the nearest `build.ysa` above `path`. A source that no build
    /// script governs has no project.
    ///
    /// # Errors
    ///
    /// Returns located build-script diagnostics or dependency-loading errors.
    pub fn resolve(path: impl Into<String>) -> Result<Self, NativeBuildError> {
        let path = path.into();
        let project = ysa_db::project::resolve_project_if_present(Path::new(&path))?;
        Ok(Self {
            path,
            project: project.map(Arc::new),
        })
    }

    /// Uses a project that the caller already resolved for a source inside it.
    #[must_use]
    pub fn in_project(path: impl Into<String>, project: Arc<ProjectManifest>) -> Self {
        Self {
            path: path.into(),
            project: Some(project),
        }
    }

    /// A source compiled without any project, such as in-memory REPL text.
    pub(crate) fn detached(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            project: None,
        }
    }

    /// The root source path exactly as the command received it.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The project that governs the root source, if any.
    #[must_use]
    pub fn project(&self) -> Option<&ProjectManifest> {
        self.project.as_deref()
    }

    /// Whether the root source is the file at `path`, comparing absolute lexical paths so that a
    /// relative command-line path matches the absolute paths of a project manifest.
    pub(crate) fn names(&self, path: &Path) -> bool {
        match (std::path::absolute(&self.path), std::path::absolute(path)) {
            (Ok(input), Ok(path)) => normalize_path(&input) == normalize_path(&path),
            _ => false,
        }
    }

    /// The shared project handle, for callers that build several inputs of one project.
    #[must_use]
    pub fn shared_project(&self) -> Option<&Arc<ProjectManifest>> {
        self.project.as_ref()
    }
}

/// A value that names the root source of one command.
///
/// A path resolves its project here, once; a [`BuildInput`] is used as already resolved.
pub trait IntoBuildInput {
    /// Converts the value into a resolved build input.
    ///
    /// # Errors
    ///
    /// Returns project-resolution errors for a path.
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError>;
}

impl IntoBuildInput for BuildInput {
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError> {
        Ok(self)
    }
}

impl IntoBuildInput for &BuildInput {
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError> {
        Ok(self.clone())
    }
}

impl IntoBuildInput for &str {
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError> {
        BuildInput::resolve(self)
    }
}

impl IntoBuildInput for String {
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError> {
        BuildInput::resolve(self)
    }
}

impl IntoBuildInput for &String {
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError> {
        BuildInput::resolve(self.as_str())
    }
}

impl IntoBuildInput for Cow<'_, str> {
    fn into_build_input(self) -> Result<BuildInput, NativeBuildError> {
        BuildInput::resolve(self.into_owned())
    }
}
