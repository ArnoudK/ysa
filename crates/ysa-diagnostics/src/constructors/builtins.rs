//! Builtin misuse diagnostics.

use crate::{Diagnostic, DiagnosticKind, Severity, Span};

impl Diagnostic {
    /// Creates a structured diagnostic for calling a value that cannot be called.
    #[must_use]
    pub fn not_callable(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NotCallable {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a `@name` that is not a builtin.
    #[must_use]
    pub fn unknown_builtin(
        name: impl Into<String>,
        hint: Option<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownBuiltin {
                name: name.into(),
                hint,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin argument count mismatch.
    #[must_use]
    pub fn builtin_argument_count_mismatch(
        builtin: impl Into<String>,
        expected: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinArgumentCountMismatch {
                builtin: builtin.into(),
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin argument expectation mismatch.
    #[must_use]
    /// Creates a structured diagnostic for builtin argument expectation mismatch.
    pub fn builtin_argument_expectation_mismatch(
        builtin: impl Into<String>,
        expectation: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinArgumentExpectationMismatch {
                builtin: builtin.into(),
                expectation: expectation.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for null requires pointer type.
    #[must_use]
    /// Creates a structured diagnostic for null requires pointer type.
    pub fn null_requires_pointer_type(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NullRequiresPointerType {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin conversion not allowed.
    #[must_use]
    /// Creates a structured diagnostic for builtin conversion not allowed.
    pub fn builtin_conversion_not_allowed(
        builtin: impl Into<String>,
        actual: impl Into<String>,
        target: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinConversionNotAllowed {
                builtin: builtin.into(),
                actual: actual.into(),
                target: target.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for allocator cannot allocate comptime only.
    #[must_use]
    /// Creates a structured diagnostic for unknown comptime builtin.
    pub fn unknown_comptime_builtin(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownComptimeBuiltin { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for comptime field access unsupported.
    #[must_use]
    /// Creates a structured diagnostic for comptime field access unsupported.
    pub fn comptime_field_access_unsupported(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComptimeFieldAccessUnsupported,
            span,
        )
    }

    /// Creates a structured diagnostic for unknown module.
    #[must_use]
    /// Creates a structured diagnostic for mem copy destination requires mutable slice.
    pub fn mem_copy_destination_requires_mutable_slice(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopyDestinationRequiresMutableSlice {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy destination requires mutable.
    #[must_use]
    /// Creates a structured diagnostic for mem copy destination requires mutable.
    pub fn mem_copy_destination_requires_mutable(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopyDestinationRequiresMutable,
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy source requires slice.
    #[must_use]
    /// Creates a structured diagnostic for mem copy source requires slice.
    pub fn mem_copy_source_requires_slice(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopySourceRequiresSlice {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy slice storage mismatch.
    #[must_use]
    /// Creates a structured diagnostic for mem copy slice storage mismatch.
    pub fn mem_copy_slice_storage_mismatch(
        builtin: impl Into<String>,
        destination: impl Into<String>,
        source: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopySliceStorageMismatch {
                builtin: builtin.into(),
                destination: destination.into(),
                source: source.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin integer argument type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for builtin integer argument type mismatch.
    pub fn builtin_integer_argument_type_mismatch(
        builtin: impl Into<String>,
        argument: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinIntegerArgumentTypeMismatch {
                builtin: builtin.into(),
                argument: argument.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin integer argument negative.
    #[must_use]
    /// Creates a structured diagnostic for builtin integer argument negative.
    pub fn builtin_integer_argument_negative(
        builtin: impl Into<String>,
        argument: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BuiltinIntegerArgumentNegative {
                builtin: builtin.into(),
                argument: argument.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem copy overlap.
    #[must_use]
    /// Creates a structured diagnostic for mem copy overlap.
    pub fn mem_copy_overlap(builtin: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemCopyOverlap {
                builtin: builtin.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem set destination requires mutable slice.
    #[must_use]
    /// Creates a structured diagnostic for mem set destination requires mutable slice.
    pub fn mem_set_destination_requires_mutable_slice(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemSetDestinationRequiresMutableSlice {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for mem set destination requires mutable.
    #[must_use]
    /// Creates a structured diagnostic for mem set destination requires mutable.
    pub fn mem_set_destination_requires_mutable(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemSetDestinationRequiresMutable,
            span,
        )
    }

    /// Creates a structured diagnostic for mem set value type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for mem set value type mismatch.
    pub fn mem_set_value_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MemSetValueTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }
}
