//! Attach assertion metadata to the lexical source, including generated procedures.

use crate::{Db, program_graph::ProgramGraph};
use ysa_diagnostics::{Diagnostic, Span};
use ysa_mir::{MirModule, Rvalue, Statement};

pub(super) fn resolve_sources(
    db: &dyn Db,
    graph: &ProgramGraph,
    mir: &mut MirModule,
) -> Result<(), Box<Diagnostic>> {
    for function in &mut mir.functions {
        let assertion_span = function
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .find_map(|statement| match statement {
                Statement::Assign {
                    value: Rvalue::Assert { source, .. },
                    ..
                }
                | Statement::Eval {
                    value: Rvalue::Assert { source, .. },
                    ..
                } => Some(source.span),
                _ => None,
            });
        let Some(span) = assertion_span else {
            continue;
        };
        let source = graph
            .procedure_sources
            .get(&function.canonical_path)
            .ok_or_else(|| {
                Box::new(
                    Diagnostic::invalid_mir(
                        "assertion procedure has no original source",
                        Some(span),
                    )
                    .with_source_path(function.canonical_path.module.display()),
                )
            })?;
        let path = source.origin_path(db);
        function
            .resolve_assertion_source(&path, &source.text(db))
            .map_err(|span: Span| {
                Box::new(
                    Diagnostic::invalid_mir(
                        "assertion source span lies outside its source",
                        Some(span),
                    )
                    .with_source_path(path),
                )
            })?;
    }
    Ok(())
}
