//! Associates loaded package identities with their declaring build settings.

use super::ProjectManifest;
use crate::{Database, SourceId};

impl Database {
    /// Applies an output's checks and each dependency's own source limits.
    /// Call after loading the project's package source graphs.
    pub fn set_project_checks(&mut self, root: SourceId, project: &ProjectManifest) {
        self.set_package_checks(
            root,
            project.build.checks,
            Some(project.package_name.clone()),
        );
        if let Some(library) = self
            .module_roots()
            .package_module_path(&project.package_name)
            .and_then(|library| self.source_id_for_path(&library))
        {
            self.set_package_checks(
                library,
                project.build.checks,
                Some(project.package_name.clone()),
            );
        }
        for (alias, dependency) in &project.dependencies {
            if let Some(library) = self
                .module_roots()
                .package_module_path(alias)
                .and_then(|library| self.source_id_for_path(&library))
            {
                self.set_package_checks(library, dependency.checks, Some(alias.clone()));
            }
        }
    }
}
