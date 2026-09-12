//! Incremental runtime effect analysis using the same MIR as compiler and editor clients.

use crate::{Database, Db, SourceId, SourceProgram, mir_diagnostics_query, mir_query};
use std::sync::Arc;
use ysa_diagnostics::Diagnostic;
use ysa_midend::effects::{RuntimeEffects, analyze_runtime_effects};

/// Runtime summaries, or the diagnostics that prevented their construction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeEffectsQueryResult {
    /// No summary is returned when the program has compiler errors.
    pub value: Option<Arc<RuntimeEffects>>,
    /// Located compiler diagnostics.
    pub diagnostics: Vec<Diagnostic>,
}

#[salsa::tracked]
pub(super) fn runtime_effects_query(
    db: &dyn Db,
    source: SourceProgram,
) -> Arc<RuntimeEffectsQueryResult> {
    let pipeline = mir_query(db, source);
    let mut diagnostics = mir_diagnostics_query(db, source).as_ref().clone();
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == ysa_diagnostics::Severity::Error)
    {
        return Arc::new(RuntimeEffectsQueryResult {
            value: None,
            diagnostics,
        });
    }
    let value = match &pipeline.mir {
        Some(mir) => match analyze_runtime_effects(mir) {
            Ok(effects) => Some(Arc::new(effects)),
            Err(error) => {
                let mut diagnostic = Diagnostic::invalid_mir(error.message, error.span);
                diagnostic.source_path = error.source_path;
                diagnostics.push(diagnostic);
                None
            }
        },
        None => None,
    };
    Arc::new(RuntimeEffectsQueryResult { value, diagnostics })
}

impl Database {
    /// Returns shared runtime effects, known call cycles, and witnesses for policy analysis.
    pub fn runtime_effects(&self, source_id: SourceId) -> Arc<RuntimeEffectsQueryResult> {
        runtime_effects_query(self, self.lookup_source(source_id))
    }
}
