//! Reference-borrowing and lifetime diagnostics.

use crate::{Diagnostic, DiagnosticKind, Severity, Span};

impl Diagnostic {
    /// Creates a structured diagnostic for return stack allocated reference.
    #[must_use]
    pub fn return_stack_allocated_reference(
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ReturnStackAllocatedReference {
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a reference lifetime violation.
    #[must_use]
    /// Creates a structured diagnostic for a reference lifetime violation.
    pub fn invalid_reference_lifetime(
        reason: impl Into<String>,
        origin: Span,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidReferenceLifetime {
                reason: reason.into(),
                origin,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for incompatible live borrows.
    #[must_use]
    /// Creates a structured diagnostic for incompatible live borrows.
    pub fn borrow_conflict(
        reason: impl Into<String>,
        borrowed_at: Span,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BorrowConflict {
                reason: reason.into(),
                borrowed_at,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a reference used after invalidation.
    #[must_use]
    /// Creates a structured diagnostic for a reference used after invalidation.
    pub fn use_after_invalidation(
        operation: impl Into<String>,
        invalidated_at: Span,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UseAfterInvalidation {
                operation: operation.into(),
                invalidated_at,
            },
            span,
        )
    }
}
