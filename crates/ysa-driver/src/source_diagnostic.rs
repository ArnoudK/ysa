//! Diagnostics paired with the source text they point into.

use std::{collections::HashMap, fs, sync::Arc};

use ysa_db::{Database, SourceId};
use ysa_diagnostics::{Diagnostic, SourceFile};

/// A diagnostic together with the source its span points into, so callers render it without
/// reloading files or recompiling the program.
#[derive(Clone, Debug)]
pub struct SourceDiagnostic {
    /// The diagnostic itself.
    pub diagnostic: Diagnostic,
    /// Source text for the diagnostic's span. `None` only for diagnostics without a span, or for
    /// a project-configuration diagnostic whose file could no longer be read.
    pub source: Option<Arc<SourceFile>>,
}

impl SourceDiagnostic {
    /// Renders the diagnostic with its source excerpt when one is available.
    #[must_use]
    pub fn render(&self) -> String {
        let diagnostic = &self.diagnostic;
        match (&self.source, &diagnostic.source_path) {
            (Some(source), _) => diagnostic.render(source),
            (None, Some(path)) => format!(
                "{path}: {}: {}",
                diagnostic.severity.label(),
                diagnostic.message
            ),
            (None, None) => format!("{}: {}", diagnostic.severity.label(), diagnostic.message),
        }
    }
}

/// Renders every diagnostic, one per line group.
pub(crate) fn render_all(diagnostics: &[SourceDiagnostic]) -> String {
    diagnostics
        .iter()
        .map(SourceDiagnostic::render)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Pairs compiler diagnostics with their database sources. A diagnostic without a source path
/// belongs to `root`, the module whose query produced it.
pub(crate) fn locate_in_database(
    db: &Database,
    root: SourceId,
    diagnostics: Vec<Diagnostic>,
) -> Vec<SourceDiagnostic> {
    let mut sources = HashMap::<SourceId, Arc<SourceFile>>::new();
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            let source_id = diagnostic
                .source_path
                .as_deref()
                .and_then(|path| db.source_id_for_origin(path))
                .unwrap_or(root);
            let source = sources
                .entry(source_id)
                .or_insert_with(|| Arc::new(db.source(source_id)));
            SourceDiagnostic {
                diagnostic,
                source: Some(Arc::clone(source)),
            }
        })
        .collect()
}

/// Pairs project-configuration diagnostics (`build.ysa`, dependency scripts) with their files.
/// Project resolution does not keep a compiler database, so each file is read once here.
pub(crate) fn locate_on_disk(diagnostics: Vec<Diagnostic>) -> Vec<SourceDiagnostic> {
    let mut sources = HashMap::<String, Option<Arc<SourceFile>>>::new();
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            let source = match (&diagnostic.source_path, diagnostic.span) {
                (Some(path), Some(_)) => sources
                    .entry(path.clone())
                    .or_insert_with(|| {
                        fs::read_to_string(path)
                            .ok()
                            .map(|text| Arc::new(SourceFile::new(path.as_str(), text)))
                    })
                    .clone(),
                _ => None,
            };
            SourceDiagnostic { diagnostic, source }
        })
        .collect()
}
