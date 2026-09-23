//! Assertion diagnostics survive optimization as explicit MIR operands.

use std::sync::Arc;
use ysa_diagnostics::{SourceFile, SourceLocation, Span};
use ysa_sema::{ModuleKey, Type};

use crate::{MirFunction, MirModule, Operand, Rvalue, Statement};

/// One value snapshot, stored as an option to represent skipped evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssertionCapture {
    /// Expression location, independent of its generated temporary.
    pub span: Span,
    /// Value type before the snapshot's option wrapper.
    pub ty: Type,
    /// `None` for a skipped expression, otherwise its value at evaluation time.
    pub snapshot: Operand,
}

/// Source and value information retained for an assertion failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssertionInfo {
    /// Original condition span.
    pub condition_span: Span,
    /// Optional user message.
    pub message: Option<String>,
    /// Resolved source metadata. Execution requires this field.
    pub report: Option<AssertionReport>,
    /// Snapshots in evaluation traversal order.
    pub captures: Vec<AssertionCapture>,
}

/// Report text resolved from the original source, never synthesized from generated MIR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssertionReport {
    /// Original condition text.
    pub condition_text: String,
    /// Source path owning the assertion.
    pub source_path: String,
    /// Assertion location, with character columns.
    pub location: SourceLocation,
    /// Procedure containing the assertion.
    pub procedure: String,
    /// Source occurrences in the same order as the captured operands.
    pub capture_sources: Vec<AssertionCaptureSource>,
}

/// Original expression text and location for one captured occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssertionCaptureSource {
    /// Exact expression text.
    pub label: String,
    /// Expression start, with character columns in the assertion's source file.
    pub location: SourceLocation,
}

impl MirModule {
    /// Attaches original source and resolves assertion text for procedures in a source module.
    ///
    /// # Errors
    /// Returns the invalid span when diagnostic metadata lies outside its source.
    pub fn resolve_source(&mut self, path: &str, text: &str) -> Result<(), Span> {
        let source = Arc::new(SourceFile::new(path, text));
        for function in &mut self.functions {
            if !matches!(&function.canonical_path.module, ModuleKey::SourcePath(p) if p.as_ref() == path)
            {
                continue;
            }
            function.resolve_source(Arc::clone(&source))?;
        }
        Ok(())
    }
}

impl MirFunction {
    /// Retains the procedure's original source and resolves its assertion locations.
    ///
    /// # Errors
    /// Returns a span that lies outside the source text.
    pub fn resolve_source(&mut self, original: Arc<SourceFile>) -> Result<(), Span> {
        let text = &original.text;
        for block in &mut self.blocks {
            for statement in &mut block.statements {
                let (Statement::Assign { value, .. } | Statement::Eval { value, .. }) = statement
                else {
                    continue;
                };
                let Rvalue::Assert { source, info, .. } = value else {
                    continue;
                };
                let prefix = text.get(..source.span.start).ok_or(source.span)?;
                let capture_sources = info
                    .captures
                    .iter()
                    .map(|capture| {
                        Ok(AssertionCaptureSource {
                            label: source_excerpt(text, capture.span)?.to_owned(),
                            location: SourceLocation::after_prefix(&text[..capture.span.start]),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                info.report = Some(AssertionReport {
                    condition_text: source_excerpt(text, info.condition_span)?.to_owned(),
                    source_path: original.path.clone(),
                    location: SourceLocation::after_prefix(prefix),
                    procedure: self.name.clone(),
                    capture_sources,
                });
            }
        }

        self.source = Some(original);
        Ok(())
    }
}

fn source_excerpt(text: &str, span: Span) -> Result<&str, Span> {
    text.get(span.start..span.end).ok_or(span)
}
