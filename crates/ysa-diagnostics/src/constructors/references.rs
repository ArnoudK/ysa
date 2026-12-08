//! Reference-borrowing and lifetime diagnostics.

use crate::{BorrowConflict, Diagnostic, DiagnosticKind, Severity, Span};

impl Diagnostic {
    /// Creates a structured diagnostic for a reference lifetime violation.
    #[must_use]
    /// Creates a structured diagnostic for a reference lifetime violation.
    pub fn invalid_reference_lifetime(reason: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidReferenceLifetime {
                reason: reason.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an access that conflicts with a live borrow.
    #[must_use]
    pub fn borrow_conflict(conflict: BorrowConflict, borrowed_at: Span, span: Span) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BorrowConflict {
                conflict,
                borrowed_at,
            },
            Some(span),
        )
    }
}
