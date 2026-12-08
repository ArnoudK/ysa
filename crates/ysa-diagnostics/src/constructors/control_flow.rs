//! Statement and operator diagnostics.

use crate::{
    Diagnostic, DiagnosticKind, ForSourceKind, Severity, Span, TypeMismatchGuidance, VoidValueUse,
};

impl Diagnostic {
    /// Creates a structured diagnostic for invalid for binding count.
    #[must_use]
    pub fn invalid_for_binding_count(source: ForSourceKind, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidForBindingCount { source },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid for source.
    #[must_use]
    /// Creates a structured diagnostic for invalid for source.
    pub fn invalid_for_source(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidForSource {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for for range bounds incompatible.
    #[must_use]
    /// Creates a structured diagnostic for for range bounds incompatible.
    pub fn for_range_bounds_incompatible(
        start: impl Into<String>,
        end: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ForRangeBoundsIncompatible {
                start: start.into(),
                end: end.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for for range requires integer bounds.
    #[must_use]
    /// Creates a structured diagnostic for for range requires integer bounds.
    pub fn for_range_requires_integer_bounds(
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ForRangeRequiresIntegerBounds {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for for range bounds incompatible with type.
    #[must_use]
    /// Creates a structured diagnostic for for range bounds incompatible with type.
    pub fn for_range_bounds_incompatible_with_type(
        start: impl Into<String>,
        end: impl Into<String>,
        range: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ForRangeBoundsIncompatibleWithType {
                start: start.into(),
                end: end.into(),
                range: range.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for ordered comparison requires numeric.
    #[must_use]
    /// Creates a structured diagnostic for ordered comparison requires numeric.
    pub fn ordered_comparison_requires_numeric(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OrderedComparisonRequiresNumeric,
            span,
        )
    }

    /// Creates a structured diagnostic for float operator requires float.
    #[must_use]
    /// Creates a structured diagnostic for float operator requires float.
    pub fn float_operator_requires_float(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::FloatOperatorRequiresFloat,
            span,
        )
    }

    /// Creates a structured diagnostic for integer arithmetic requires integer.
    #[must_use]
    /// Creates a structured diagnostic for integer arithmetic requires integer.
    pub fn integer_arithmetic_requires_integer(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::IntegerArithmeticRequiresInteger,
            span,
        )
    }

    /// Creates a structured diagnostic for operator operands untyped.
    #[must_use]
    /// Creates a structured diagnostic for operator operands untyped.
    pub fn operator_operands_untyped(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OperatorOperandsUntyped,
            span,
        )
    }

    /// Creates a structured diagnostic for operator operands incompatible.
    #[must_use]
    /// Creates a structured diagnostic for operator operands incompatible.
    pub fn operator_operands_incompatible(
        left: impl Into<String>,
        right: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OperatorOperandsIncompatible {
                left: left.into(),
                right: right.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for wrapping or bitwise requires integer.
    #[must_use]
    /// Creates a structured diagnostic for wrapping or bitwise requires integer.
    pub fn wrapping_or_bitwise_requires_integer(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::WrappingOrBitwiseRequiresInteger,
            span,
        )
    }

    /// Creates a structured diagnostic for comparison operands untyped.
    #[must_use]
    /// Creates a structured diagnostic for comparison operands untyped.
    pub fn comparison_operands_untyped(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComparisonOperandsUntyped,
            span,
        )
    }

    /// Creates a structured diagnostic for comparison operands incompatible.
    #[must_use]
    /// Creates a structured diagnostic for comparison operands incompatible.
    pub fn comparison_operands_incompatible(
        left: impl Into<String>,
        right: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComparisonOperandsIncompatible {
                left: left.into(),
                right: right.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for float comparison requires float.
    #[must_use]
    /// Creates a structured diagnostic for float comparison requires float.
    pub fn float_comparison_requires_float(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::FloatComparisonRequiresFloat,
            span,
        )
    }

    /// Creates a structured diagnostic for plain comparison does not compare floats.
    #[must_use]
    /// Creates a structured diagnostic for plain comparison does not compare floats.
    pub fn plain_comparison_does_not_compare_floats(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::PlainComparisonDoesNotCompareFloats,
            span,
        )
    }

    /// Creates a structured diagnostic for comparison requires integer or bool.
    #[must_use]
    /// Creates a structured diagnostic for comparison requires integer or bool.
    pub fn comparison_requires_integer_or_bool(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ComparisonRequiresIntegerOrBool,
            span,
        )
    }

    /// Creates a structured diagnostic for const int divide by zero.
    #[must_use]
    /// Creates a structured diagnostic for const int divide by zero.
    pub fn const_int_divide_by_zero(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ConstIntDivideByZero, span)
    }

    /// Creates a structured diagnostic for const int modulo by zero.
    #[must_use]
    /// Creates a structured diagnostic for const int modulo by zero.
    pub fn const_int_modulo_by_zero(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ConstIntModuloByZero, span)
    }

    /// Creates a structured diagnostic for float operation in const int.
    #[must_use]
    /// Creates a structured diagnostic for while condition type mismatch.
    pub fn while_condition_type_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::WhileConditionTypeMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a non-boolean match guard.
    #[must_use]
    /// Creates a structured diagnostic for break outside loop.
    pub fn break_outside_loop(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::BreakOutsideLoop, span)
    }

    /// Creates a structured diagnostic for continue outside loop.
    #[must_use]
    /// Creates a structured diagnostic for continue outside loop.
    pub fn continue_outside_loop(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::ContinueOutsideLoop, span)
    }

    /// Creates a structured diagnostic for an unknown loop label.
    #[must_use]
    /// Creates a structured diagnostic for an unknown loop label.
    pub fn unknown_loop_label(label: &str, available: &[String], span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownLoopLabel {
                label: label.to_string(),
                available: available.to_vec(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for give outside catch.
    #[must_use]
    /// Creates a structured diagnostic for give outside catch.
    pub fn give_outside_catch(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::GiveOutsideCatch, span)
    }

    /// Creates a structured diagnostic for a struct type declared in a runtime procedure body.
    #[must_use]
    pub fn local_struct_type(name: String, span: Span) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::LocalStructType { name },
            Some(span),
        )
    }

    /// Creates a structured diagnostic for a `void` call used as a value.
    #[must_use]
    pub fn void_value(usage: VoidValueUse, span: Span) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::VoidValue { usage },
            Some(span),
        )
    }

    /// Creates a structured diagnostic for give type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for give type mismatch.
    pub fn give_type_mismatch(
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::give_type_mismatch_with_guidance(expected, actual, None, span)
    }

    /// Creates a structured diagnostic for give type mismatch with guidance.
    #[must_use]
    /// Creates a structured diagnostic for give type mismatch with guidance.
    pub fn give_type_mismatch_with_guidance(
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::GiveTypeMismatch {
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for return stack allocated reference.
    #[must_use]
    /// Creates a structured diagnostic for missing return.
    pub fn missing_return(expected: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingReturn {
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unreachable code.
    #[must_use]
    /// Creates a structured diagnostic for unreachable code.
    pub fn unreachable_code(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::UnreachableCode, span)
    }

    /// Creates a structured diagnostic for discarded value.
    #[must_use]
    /// Creates a structured diagnostic for discarded value.
    pub fn discarded_value(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DiscardedValue {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for control flow in defer.
    #[must_use]
    /// Creates a structured diagnostic for control flow in defer.
    pub fn control_flow_in_defer(keyword: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ControlFlowInDefer {
                keyword: keyword.into(),
            },
            span,
        )
    }
}
