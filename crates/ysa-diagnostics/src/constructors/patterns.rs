//! Pattern-match diagnostics.

use crate::{Diagnostic, DiagnosticKind, Severity, Span};

impl Diagnostic {
    /// Creates a structured diagnostic for duplicate match arm.
    #[must_use]
    pub fn duplicate_match_arm(pattern: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DuplicateMatchArm {
                pattern: pattern.into(),
            },
            span,
        )
    }

    /// Creates a diagnostic for a repeated binding in one recursive match pattern.
    #[must_use]
    /// Creates a diagnostic for a repeated binding in one recursive match pattern.
    pub fn duplicate_pattern_binding(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DuplicatePatternBinding { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for a match arm covered by a previous arm.
    #[must_use]
    /// Creates a structured diagnostic for a match arm covered by a previous arm.
    pub fn unreachable_match_arm(reason: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnreachableMatchArm {
                reason: reason.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid variant pattern.
    #[must_use]
    /// Creates a structured diagnostic for invalid variant pattern.
    pub fn invalid_variant_pattern(
        variant: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidVariantPattern {
                variant: variant.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown error variant.
    #[must_use]
    /// Creates a structured diagnostic for unknown error variant.
    pub fn unknown_error_variant(variant: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownErrorVariant {
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant pattern unexpected capture.
    #[must_use]
    /// Creates a structured diagnostic for tag variant pattern unexpected capture.
    pub fn tag_variant_pattern_unexpected_capture(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantPatternUnexpectedCapture {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant pattern missing capture.
    #[must_use]
    /// Creates a structured diagnostic for tag variant pattern missing capture.
    pub fn tag_variant_pattern_missing_capture(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantPatternMissingCapture {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for option none pattern mismatch.
    #[must_use]
    /// Creates a structured diagnostic for option none pattern mismatch.
    pub fn option_none_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OptionNonePatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for option some pattern mismatch.
    #[must_use]
    /// Creates a structured diagnostic for option some pattern mismatch.
    pub fn option_some_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OptionSomePatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for int pattern mismatch.
    #[must_use]
    /// Creates a structured diagnostic for int pattern mismatch.
    pub fn int_pattern_mismatch(
        value: i128,
        actual: impl Into<String>,
        range: Option<(i128, i128)>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::IntPatternMismatch {
                value,
                actual: actual.into(),
                range,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an empty or reversed match range.
    #[must_use]
    /// Creates a structured diagnostic for an empty or reversed match range.
    pub fn invalid_match_range(range: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidMatchRange {
                range: range.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for bool pattern mismatch.
    #[must_use]
    /// Creates a structured diagnostic for bool pattern mismatch.
    pub fn bool_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::BoolPatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for string pattern mismatch.
    #[must_use]
    /// Creates a structured diagnostic for string pattern mismatch.
    pub fn string_pattern_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::StringPatternMismatch {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for non exhaustive match.
    #[must_use]
    /// Creates a structured diagnostic for non exhaustive match.
    pub fn non_exhaustive_match(span: Option<Span>) -> Self {
        Self::from_kind(Severity::Error, DiagnosticKind::NonExhaustiveMatch, span)
    }

    /// Creates a structured diagnostic for invalid for binding count.
    #[must_use]
    /// Creates a structured diagnostic for a non-boolean match guard.
    pub fn match_guard_type_mismatch(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MatchGuardTypeMismatch {
                actual: actual.into(),
            },
            span,
        )
    }
}
