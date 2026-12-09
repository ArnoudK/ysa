//! Struct, tag, union, and container diagnostics.

use crate::{Diagnostic, DiagnosticKind, Severity, Span, TypeMismatchGuidance};

impl Diagnostic {
    /// Creates a structured diagnostic for invalid tag construction.
    #[must_use]
    pub fn invalid_tag_construction(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidTagConstruction,
            span,
        )
    }

    /// Creates a structured diagnostic for tag struct literal construction.
    #[must_use]
    /// Creates a structured diagnostic for tag struct literal construction.
    pub fn tag_struct_literal_construction(span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagStructLiteralConstruction,
            span,
        )
    }

    /// Creates a diagnostic for an operation requiring an opaque representation.
    #[must_use]
    /// Creates a diagnostic for an operation requiring an opaque representation.
    pub fn opaque_operation(
        name: impl Into<String>,
        operation: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::OpaqueOperation {
                name: name.into(),
                operation: operation.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown tag variant.
    #[must_use]
    /// Creates a structured diagnostic for unknown tag variant.
    pub fn unknown_tag_variant(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownTagVariant {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant unexpected payload.
    #[must_use]
    /// Creates a structured diagnostic for tag variant unexpected payload.
    pub fn tag_variant_unexpected_payload(
        tag: impl Into<String>,
        variant: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantUnexpectedPayload {
                tag: tag.into(),
                variant: variant.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant payload type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for tag variant payload type mismatch.
    pub fn tag_variant_payload_type_mismatch(
        tag: impl Into<String>,
        variant: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantPayloadTypeMismatch {
                tag: tag.into(),
                variant: variant.into(),
                expected: expected.into(),
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for tag variant missing payload.
    #[must_use]
    /// Creates a structured diagnostic for tag variant missing payload.
    pub fn tag_variant_missing_payload(
        tag: impl Into<String>,
        variant: impl Into<String>,
        expected: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::TagVariantMissingPayload {
                tag: tag.into(),
                variant: variant.into(),
                expected: expected.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for invalid struct literal target.
    #[must_use]
    /// Creates a structured diagnostic for invalid struct literal target.
    /// Creates a structured diagnostic for an invalid inline-assembly use.
    pub fn invalid_asm(message: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidAsm {
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid untagged-union use.
    pub fn invalid_union(
        union: impl Into<String>,
        message: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidUnion {
                union: union.into(),
                message: message.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for an invalid struct literal target.
    #[must_use]
    pub fn invalid_struct_literal_target(actual: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::InvalidStructLiteralTarget {
                actual: actual.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for a type name that names nothing visible.
    #[must_use]
    pub fn unknown_type(name: impl Into<String>, span: Span) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownType { name: name.into() },
            Some(span),
        )
    }

    /// Creates a structured diagnostic for unknown struct type.
    #[must_use]
    pub fn unknown_struct_type(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownStructType { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for duplicate struct field.
    #[must_use]
    /// Creates a structured diagnostic for duplicate struct field.
    pub fn duplicate_struct_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::DuplicateStructField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown struct field.
    #[must_use]
    /// Creates a structured diagnostic for unknown struct field.
    pub fn unknown_struct_field(
        structure: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownStructField {
                structure: structure.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for struct field type mismatch.
    #[must_use]
    /// Creates a structured diagnostic for struct field type mismatch.
    pub fn struct_field_type_mismatch(
        field: impl Into<String>,
        expected: impl Into<String>,
        actual: impl Into<String>,
        guidance: Option<TypeMismatchGuidance>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::StructFieldTypeMismatch {
                field: field.into(),
                expected: expected.into(),
                actual: actual.into(),
                guidance,
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing struct field.
    #[must_use]
    /// Creates a structured diagnostic for missing struct field.
    pub fn missing_struct_field(
        structure: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingStructField {
                structure: structure.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing tag value field.
    #[must_use]
    /// Creates a structured diagnostic for missing tag value field.
    pub fn missing_tag_value_field(
        tag: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingTagValueField {
                tag: tag.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing slice field.
    #[must_use]
    /// Creates a structured diagnostic for missing slice field.
    pub fn missing_slice_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingSliceField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing unknown array field.
    #[must_use]
    /// Creates a structured diagnostic for missing unknown array field.
    pub fn missing_unknown_array_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingUnknownArrayField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing string field.
    #[must_use]
    /// Creates a structured diagnostic for missing string field.
    pub fn missing_string_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingStringField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for nullable field access.
    #[must_use]
    /// Creates a structured diagnostic for nullable field access.
    pub fn nullable_field_access(
        nullable: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NullableFieldAccess {
                nullable: nullable.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for nullable dereference.
    #[must_use]
    /// Creates a structured diagnostic for nullable dereference.
    pub fn nullable_dereference(nullable_pointer: bool, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NullableDereference { nullable_pointer },
            span,
        )
    }

    /// Creates a structured diagnostic for module value field.
    #[must_use]
    /// Creates a structured diagnostic for module value field.
    pub fn module_value_field(field: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::ModuleValueField {
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for missing type field.
    #[must_use]
    /// Creates a structured diagnostic for missing type field.
    pub fn missing_type_field(
        ty: impl Into<String>,
        field: impl Into<String>,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::MissingTypeField {
                ty: ty.into(),
                field: field.into(),
            },
            span,
        )
    }

    /// Creates a structured diagnostic for not container.
    #[must_use]
    /// Creates a structured diagnostic for not container.
    pub fn not_container(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NotContainer { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for unknown container.
    #[must_use]
    /// Creates a structured diagnostic for unknown container.
    pub fn unknown_container(name: impl Into<String>, span: Option<Span>) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::UnknownContainer { name: name.into() },
            span,
        )
    }

    /// Creates a structured diagnostic for non indexable type.
    #[must_use]
    /// Creates a structured diagnostic for non indexable type.
    pub fn non_indexable_type(
        actual: impl Into<String>,
        assignment_target: bool,
        span: Option<Span>,
    ) -> Self {
        Self::from_kind(
            Severity::Error,
            DiagnosticKind::NonIndexableType {
                actual: actual.into(),
                assignment_target,
            },
            span,
        )
    }
}
