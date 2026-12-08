//! Type-mismatch and semantic typing diagnostics.

use crate::{CallableKind, Diagnostic, DiagnosticKind, Severity, Span, TypeMismatchGuidance};

impl Diagnostic {
    /// Creates a structured diagnostic for return type mismatch.
    #[must_use]
    pub fn return_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::return_type_mismatch_with_guidance(expected, actual, None, span)
    }

    /// Creates a structured diagnostic for return type mismatch with guidance.
    #[must_use]
    /// Creates a structured diagnostic for return type mismatch with guidance.
    pub fn return_type_mismatch_with_guidance(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ReturnTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for slicing a fixed array that is not
    /// stored in a place.
    #[must_use]
    pub fn slice_of_temporary_array(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::SliceOfTemporaryArray, span)
    }

    /// Creates a structured diagnostic for a runtime read of a module
    /// constant whose value has no runtime form.
    #[must_use]
    pub fn constant_not_readable_at_runtime(
        name: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ConstantNotReadableAtRuntime {
                name: name.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a sequence of untyped numbers that
    /// needs a declared type.
    #[must_use]
    pub fn untyped_sequence(
        name: impl Into<String>,
        actual: impl Into<String>,
        suggested: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UntypedSequence {
                name: name.into(),
                actual: actual.into(),
                suggested: suggested.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a binding whose value has the wrong type.
    #[must_use]
    pub fn binding_type_mismatch(
        binding: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BindingTypeMismatch {
                binding: binding.into(),
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for assignment type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for assignment type mismatch.
    pub fn assignment_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::AssignmentTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for orelse fallback type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for orelse fallback type mismatch.
    pub fn orelse_fallback_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OrElseFallbackTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for call argument type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for call argument type mismatch.
    pub fn call_argument_type_mismatch(
        parameter: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CallArgumentTypeMismatch {
                parameter: parameter.into(),
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing container member.
    #[must_use]
    /// Creates a structured diagnostic for missing container member.
    pub fn missing_container_member(
        container: impl Into<String>,
        member: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingContainerMember {
                container: container.into(),
                member: member.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for protocol constraint requires type param.
    #[must_use]
    /// Creates a structured diagnostic for protocol constraint requires type param.
    pub fn protocol_constraint_requires_type_param(
        protocol: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ProtocolConstraintRequiresTypeParam {
                protocol: protocol.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown protocol.
    #[must_use]
    /// Creates a structured diagnostic for unknown protocol.
    pub fn unknown_protocol(protocol: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownProtocol {
                protocol: protocol.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for const requires comptime value.
    #[must_use]
    /// Creates a structured diagnostic for const requires comptime value.
    pub fn const_requires_comptime_value(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ConstRequiresComptimeValue { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for runtime only value use.
    #[must_use]
    /// Creates a structured diagnostic for runtime only value use.
    pub fn runtime_only_value_use(
        context: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::RuntimeOnlyValueUse {
                context: context.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for builtin argument count mismatch.
    #[must_use]
    /// Creates a structured diagnostic for call argument count mismatch.
    pub fn call_argument_count_mismatch(
        callable: CallableKind,
        name: Option<String>,
        expected: usize,
        actual: usize,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CallArgumentCountMismatch {
                callable,
                name,
                expected,
                actual,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for runtime generic requires type args.
    #[must_use]
    /// Creates a structured diagnostic for runtime generic requires type args.
    pub fn runtime_generic_requires_type_args(
        proc_name: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::RuntimeGenericRequiresTypeArgs {
                proc_name: proc_name.into(),
            },
            span,
        )
    }
}
