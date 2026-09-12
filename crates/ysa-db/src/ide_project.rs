//! Project loading for open editor buffers.

use std::{collections::HashSet, path::Path};

use crate::{
    BuildChecks, Database, LspWorkspace,
    project::{ProjectError, ProjectManifest, normalize_path, resolve_project_in},
    source_loading::{load_package_source_graph, load_source_graph},
};
use salsa::Setter;
use ysa_diagnostics::{Diagnostic, DiagnosticKind, Severity, Span};
use ysa_sema::package_source_path;

impl LspWorkspace {
    /// Lists open documents in stable order for diagnostic publication.
    #[must_use]
    pub fn open_document_paths(&self) -> Vec<String> {
        let mut paths = self.open_documents.keys().cloned().collect::<Vec<_>>();
        paths.sort();
        paths
    }

    /// Reloads closed sources after a watched-file or save notification.
    pub fn refresh_disk_sources(&mut self) {
        for id in self.db.all_source_ids() {
            let source = self.db.lookup_source(id);
            let path = source.origin_path(&self.db);
            if self.open_documents.contains_key(&path)
                || path == ysa_sema::builtin_module_path()
                || self.db.source_id_for_path(&source.path(&self.db)) != Some(id)
            {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                if text != source.text(&self.db) {
                    self.db.update_source(id, text);
                }
            } else {
                // Remove stale identities. The shared loader reports the read error
                // if an open document still requires this source.
                self.db.source_programs.forget(id);
                self.db.bump_source_catalog();
            }
        }
        self.refresh_projects();
    }

    pub(super) fn refresh_projects(&mut self) {
        self.project_diagnostics.clear();
        self.import_error = None;
        let paths = self.open_document_paths();
        let mut scripts = Database::new();
        for path in &paths {
            let id = self.open_documents[path];
            scripts.insert_source(path.clone(), self.db.source(id).text);
        }
        let projects = self.resolve_open_projects(&mut scripts, paths);
        for (path, project) in projects {
            let id = self.open_documents[&path];
            self.db.set_build_checks(id, BuildChecks::default());
            match project {
                Ok(project) => {
                    // Build procedures run at compile time, outside runtime restrictions.
                    if normalize_path(&project.script_path) != path {
                        if let Err(error) = self.load_project_sources(&path, &project) {
                            self.project_diagnostics.insert(
                                path.clone(),
                                vec![project_error(&path, error.to_string())],
                            );
                        }
                        self.db.set_project_checks(id, &project);
                        if project.build.checks.forbid_recursion
                            && !self.project_diagnostics.contains_key(&path)
                        {
                            self.refresh_test_checks(&path, id);
                        }
                    }
                }
                Err(ProjectError::Diagnostics(diagnostics)) => {
                    self.project_diagnostics.insert(path.clone(), diagnostics);
                }
                Err(error) => {
                    self.project_diagnostics
                        .insert(path.clone(), vec![project_error(&path, error.to_string())]);
                }
            }
            if let Err(error) = self.db.load_source_imports_from_disk(id) {
                self.import_error = Some(error.to_string());
            }
        }
        // Retain script text for source locations and UTF-16 diagnostic ranges.
        for id in scripts.all_source_ids() {
            let source = scripts.source(id);
            if self.db.source_id_for_path(&source.path).is_none() {
                self.db.insert_source(source.path, source.text);
            }
        }
    }

    fn resolve_open_projects(
        &mut self,
        scripts: &mut Database,
        paths: Vec<String>,
    ) -> Vec<(String, Result<ProjectManifest, ProjectError>)> {
        let mut aliases = std::collections::HashMap::<String, String>::new();
        let projects = paths.into_iter().map(|path| {
            let project = resolve_project_in(scripts, Path::new(&path)).and_then(|project| {
                let libraries = project.library.iter().map(|library| (&project.package_name, &library.path))
                    .chain(project.dependencies.iter().map(|(alias, dependency)| (alias, &dependency.library_path)));
                for (alias, library) in libraries {
                    let module = package_source_path(alias);
                    let physical = normalize_path(library);
                    if let Some(previous) = aliases.get(&module) && previous != &physical {
                        return Err(ProjectError::Config(format!("dependency alias `{alias}` resolves to both `{previous}` and `{physical}`; aliases must identify one package per language-server workspace")));
                    }
                    aliases.insert(module, physical);
                }
                Ok(project)
            });
            (path, project)
        }).collect();
        self.db
            .source_programs
            .retain_packages(&aliases.into_keys().collect());
        self.db.bump_source_catalog();
        projects
    }

    fn refresh_test_checks(&mut self, path: &str, source_id: crate::SourceId) {
        let parsed = self.db.parse(source_id);
        let names = parsed
            .value
            .items
            .iter()
            .filter_map(|item| match item {
                ysa_syntax::ItemSyntax::Test(test) => Some(test.display_name.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut diagnostics = Vec::new();
        for name in names {
            self.db.set_test_entry(source_id, name);
            diagnostics.extend(self.db.mir_diagnostics(source_id));
        }
        let source = self.db.lookup_source(source_id);
        if source.test_entry(&self.db).is_some() {
            source.set_test_entry(&mut self.db).to(None);
        }
        if !diagnostics.is_empty() {
            self.project_diagnostics
                .insert(path.to_owned(), crate::dedup_diagnostics(diagnostics));
        }
    }

    fn load_project_sources(
        &mut self,
        path: &str,
        project: &ProjectManifest,
    ) -> std::io::Result<()> {
        let target = self.db.target;
        let mut visited = HashSet::new();
        if let Some(library) = &project.library
            && normalize_path(&library.path) != path
        {
            load_package_source_graph(
                &mut self.db,
                &library.path,
                &package_source_path(&project.package_name),
                &mut visited,
                target,
            )?;
        }
        for (alias, dependency) in &project.dependencies {
            load_package_source_graph(
                &mut self.db,
                &dependency.library_path,
                &package_source_path(alias),
                &mut visited,
                target,
            )?;
        }
        load_source_graph(&mut self.db, path, &mut visited, target)?;
        Ok(())
    }
}

fn project_error(path: &str, message: String) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        kind: DiagnosticKind::InvalidBuildScript {
            message: message.clone(),
        },
        message,
        span: Some(Span::new(0, 0)),
        source_path: Some(path.to_owned()),
    }
}
