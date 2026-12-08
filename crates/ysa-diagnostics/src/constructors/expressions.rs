//! Expression-level diagnostics.

use crate::{AssignmentTargetReason, Diagnostic, DiagnosticKind, Severity, SliceRangeBound, Span};

impl Diagnostic {
    /// Creates a structured diagnostic for unknown binding.
    #[must_use]
    pub fn unknown_binding(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownBinding { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for non pointer dereference.
    #[must_use]
    /// Creates a structured diagnostic for non pointer dereference.
    pub fn non_pointer_dereference(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NonPointerDereference {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unary `-` on an operand that is not
    /// a signed integer or a float.
    #[must_use]
    pub fn invalid_unary_negation(actual: impl Into<String>, span: Span) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidUnaryNegation {
                actual: actual.into(),
            },
            Some(span),
        )
    }

    /// Creates a structured diagnostic for logical not requires bool.
    #[must_use]
    /// Creates a structured diagnostic for logical not requires bool.
    pub fn logical_not_requires_bool(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LogicalNotRequiresBool {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a non-`bool` operand of `and` / `or`.
    #[must_use]
    pub fn logical_operator_requires_bool(
        operator: impl Into<String>,
        side: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LogicalOperatorRequiresBool {
                operator: operator.into(),
                side: side.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for array element type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for array element type mismatch.
    pub fn array_element_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ArrayElementTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for option some argument count mismatch.
    #[must_use]
    /// Creates a structured diagnostic for option some argument count mismatch.
    pub fn option_some_argument_count_mismatch(actual: usize, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OptionSomeArgumentCountMismatch { actual },
            span,
        )
    }

    /// Creates a structured diagnostic for try error type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for try error type mismatch.
    pub fn try_error_type_mismatch(
        actual_error: impl Into<String>,
        return_error: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TryErrorTypeMismatch {
                actual_error: actual_error.into(),
                return_error: return_error.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for try requires error union return.
    #[must_use]
    /// Creates a structured diagnostic for try requires error union return.
    pub fn try_requires_error_union_return(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TryRequiresErrorUnionReturn,
            span,
        )
    }

    /// Creates a structured diagnostic for try requires error union.
    #[must_use]
    /// Creates a structured diagnostic for try requires error union.
    pub fn try_requires_error_union(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TryRequiresErrorUnion {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for orelse requires option.
    #[must_use]
    /// Creates a structured diagnostic for orelse requires option.
    pub fn orelse_requires_option(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OrElseRequiresOption {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for catch requires error union.
    #[must_use]
    /// Creates a structured diagnostic for catch requires error union.
    pub fn catch_requires_error_union(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CatchRequiresErrorUnion {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for catch block must give or return.
    #[must_use]
    /// Creates a structured diagnostic for catch block must give or return.
    pub fn catch_block_must_give_or_return(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CatchBlockMustGiveOrReturn,
            span,
        )
    }

    #[must_use]
    /// Creates a structured diagnostic for unknown inferred member.
    pub fn unknown_inferred_member(member: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownInferredMember {
                member: member.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for address of non place.
    #[must_use]
    /// Creates a structured diagnostic for address of non place.
    pub fn address_of_non_place(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::AddressOfNonPlace, span)
    }

    /// Creates a structured diagnostic for invalid index type.
    #[must_use]
    /// Creates a structured diagnostic for invalid index type.
    pub fn invalid_index_type(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidIndexType {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid slice range bound.
    #[must_use]
    /// Creates a structured diagnostic for invalid slice range bound.
    pub fn invalid_slice_range_bound(
        bound: SliceRangeBound,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidSliceRangeBound {
                bound,
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for non slice range target.
    #[must_use]
    /// Creates a structured diagnostic for non slice range target.
    pub fn non_slice_range_target(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NonSliceRangeTarget {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid tag construction.
    #[must_use]
    /// Creates a structured diagnostic for float operation in const int.
    pub fn float_operation_in_const_int(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::FloatOperationInConstInt,
            span,
        )
    }

    /// Creates a structured diagnostic for const int operation overflow or invalid.
    #[must_use]
    /// Creates a structured diagnostic for const int operation overflow or invalid.
    pub fn const_int_operation_overflow_or_invalid(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ConstIntOperationOverflowOrInvalid,
            span,
        )
    }

    /// Creates a structured diagnostic for invalid assignment target.
    #[must_use]
    /// Creates a structured diagnostic for invalid assignment target.
    pub fn invalid_assignment_target(
        root: impl Into<String>,
        reason: AssignmentTargetReason,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidAssignmentTarget {
                root: root.into(),
                reason,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for while condition type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for unhandled error union expression.
    pub fn unhandled_error_union_expression(ty: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnhandledErrorUnionExpression { ty: ty.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for call argument count mismatch.
    #[must_use]
    /// Creates a structured diagnostic for invalid shift count.
    pub fn invalid_shift_count(count: i64, width: u32, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidShiftCount { count, width },
            span,
        )
    }
}
