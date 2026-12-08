//! Core diagnostic constructors shared across compiler stages.

use crate::{Diagnostic, DiagnosticKind, Severity, SourceLocation, Span};

impl Diagnostic {
    /// Reports a declaration that hides a primitive type name.
    #[must_use]
    pub fn shadowed_builtin_type(name: impl Into<String>, span: Span) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ShadowedBuiltinType { name: name.into() },
            Some(span),
        )
    }

    /// Reports both the new binding and the original declaration it hides.
    #[must_use]
    pub fn shadowed_name(
        name: impl Into<String>,
        span: Span,
        previous: Span,
        location: SourceLocation,
        in_pattern: bool,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ShadowedName {
                name: name.into(),
                previous,
                location,
                in_pattern,
            },
            Some(span),
        )
    }

    /// Creates a source diagnostic for an unavailable target feature.
    #[must_use]
    pub fn unsupported_target_feature(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnsupportedTargetFeature {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid flags declaration or operation.
    #[must_use]
    pub fn invalid_flags(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidFlags {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid tag representation.
    #[must_use]
    pub fn invalid_tag(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidTag {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid builtin use.
    #[must_use]
    pub fn invalid_builtin_use(
        builtin: impl Into<String>,
        message: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        let builtin = builtin.into();
        let message = message.into();
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidBuiltinUse { builtin, message },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid native export declaration.
    #[must_use]
    /// Creates a structured diagnostic for an invalid native export declaration.
    pub fn invalid_export(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidExport {
                message: message.into(),
            },
            span,
        )
    }
    /// Creates a structured diagnostic for malformed MIR.
    #[must_use]
    /// Creates a structured diagnostic for malformed MIR.
    pub fn invalid_mir(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidMir {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for parse error.
    #[must_use]
    /// Creates a structured diagnostic for parse error.
    pub fn parse_error(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ParseError {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for return type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for compile error.
    pub fn compile_error(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::CompileError {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown comptime builtin.
    #[must_use]
    /// Creates a structured diagnostic for from kind.
    pub fn from_kind(severity: Severity, kind: DiagnosticKind, span: Option<Span>) -> Self {
        let message = kind.render();
        Self {
            severity,
            kind,
            message,
            span,
            source_path: None,
        }
    }
}
