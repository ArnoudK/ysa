//! Allocator capability diagnostics.

use crate::{Diagnostic, DiagnosticKind, Severity, Span};

impl Diagnostic {
    /// Creates a structured diagnostic for allocator cannot allocate comptime only.
    #[must_use]
    pub fn allocator_cannot_allocate_comptime_only(
        builtin: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorCannotAllocateComptimeOnly {
                builtin: builtin.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator unsupported operation.
    #[must_use]
    /// Creates a structured diagnostic for allocator unsupported operation.
    pub fn allocator_unsupported_operation(
        builtin: impl Into<String>,
        allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorUnsupportedOperation {
                builtin: builtin.into(),
                allocator: allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator value mismatch.
    #[must_use]
    /// Creates a structured diagnostic for allocator value mismatch.
    pub fn allocator_value_mismatch(
        builtin: impl Into<String>,
        allocator: impl Into<String>,
        value_allocator: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorValueMismatch {
                builtin: builtin.into(),
                allocator: allocator.into(),
                value_allocator: value_allocator.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator free unsupported.
    #[must_use]
    /// Creates a structured diagnostic for allocator free unsupported.
    pub fn allocator_free_unsupported(supported: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorFreeUnsupported {
                supported: supported.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator free requires pointer or slice.
    #[must_use]
    /// Creates a structured diagnostic for allocator free requires pointer or slice.
    pub fn allocator_free_requires_pointer_or_slice(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorFreeRequiresPointerOrSlice,
            span,
        )
    }

    /// Creates a structured diagnostic for this requires type container.
    #[must_use]
    /// Creates a structured diagnostic for allocator policy needs context.
    pub fn allocator_policy_needs_context(policy: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AllocatorPolicyNeedsContext {
                policy: policy.into(),
            },
            span,
        )
    }
}
