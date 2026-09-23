//! Retain each MIR procedure's original source and resolve assertion reports.

use crate::{Db, program_graph::ProgramGraph};
use std::{collections::HashMap, sync::Arc};
use ysa_diagnostics::{Diagnostic, SourceFile, Span};
use ysa_mir::{MirModule, Statement};

pub(super) fn resolve_sources(
    db: &dyn Db,
    graph: &ProgramGraph,
    mir: &mut MirModule,
) -> Result<(), Box<Diagnostic>> {
    let mut sources = HashMap::new();
    for function in &mut mir.functions {
        let span = function
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .map(|statement| match statement {
                Statement::Assign { source, .. }
                | Statement::Eval { source, .. }
                | Statement::Asm { source, .. } => source.span,
            })
            .next();
        let source = graph
            .procedure_sources
            .get(&function.canonical_path)
            .ok_or_else(|| {
                Box::new(
                    Diagnostic::invalid_mir("MIR procedure has no original source", span)
                        .with_source_path(function.canonical_path.module.display()),
                )
            })?;
        let original = sources
            .entry(*source)
            .or_insert_with(|| Arc::new(SourceFile::new(source.origin_path(db), source.text(db))));
        function
            .resolve_source(Arc::clone(original))
            .map_err(|span: Span| {
                Box::new(
                    Diagnostic::invalid_mir(
                        "assertion source span lies outside its source",
                        Some(span),
                    )
                    .with_source_path(&original.path),
                )
            })?;
    }
    Ok(())
}
