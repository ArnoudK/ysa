use super::types::types_compatible_with_value;
use super::{
    AggregateKind, Arc, Binding, Diagnostic, FieldDecl, HashSet, MatchArm, MatchPattern, Span,
    StructTable, Type, Value, syntax,
};
use crate::StructPatternField;

pub(crate) fn lookup_field_decl<'a>(
    ty: &Type,
    field: &str,
    struct_table: &'a StructTable,
) -> Option<&'a FieldDecl> {
    match ty {
        Type::Aggregate(aggregate) => {
            struct_table
                .get_aggregate(aggregate)
                .and_then(|info| match info.kind {
                    AggregateKind::Struct => info.fields.get(field),
                    AggregateKind::Tag | AggregateKind::Flags(_) | AggregateKind::Opaque => None,
                })
        }
        _ => None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "all aggregate field diagnostics stay consistent"
)]
pub(crate) fn lookup_field_type(
    ty: &Type,
    field: &str,
    field_span: Span,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> Type {
    match ty {
        Type::Target => match field {
            "kind" => Type::TargetKind,
            "arch" => Type::TargetArch,
            "os" => Type::TargetOs,
            "triple" => Type::String,
            _ => {
                diagnostics.push(Diagnostic::missing_target_field(field, Some(field_span)));
                Type::Unknown
            }
        },
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .and_then(|info| match info.kind {
                AggregateKind::Struct => info.fields.get(field).map(|field| field.ty.clone()),
                AggregateKind::Tag => {
                    diagnostics.push(Diagnostic::missing_tag_value_field(
                        aggregate.name.as_ref(),
                        field,
                        Some(field_span),
                    ));
                    None
                }
                AggregateKind::Flags(_) => {
                    diagnostics.push(Diagnostic::invalid_struct_literal_target(
                        aggregate.name.to_string(),
                        Some(field_span),
                    ));
                    None
                }
                AggregateKind::Opaque => {
                    diagnostics.push(Diagnostic::opaque_operation(
                        aggregate.name.as_ref(),
                        "field access",
                        Some(field_span),
                    ));
                    None
                }
            })
            .unwrap_or(Type::Unknown),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => match field {
            "len" => Type::U64,
            "ptr" => Type::UnknownArray {
                element: Arc::clone(element),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            },
            _ => {
                diagnostics.push(Diagnostic::missing_slice_field(field, Some(field_span)));
                Type::Unknown
            }
        },
        Type::UnknownArray { .. } => {
            diagnostics.push(Diagnostic::missing_unknown_array_field(
                field,
                Some(field_span),
            ));
            Type::Unknown
        }
        Type::String => match field {
            "len" => Type::U64,
            "ptr" => Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            },
            _ => {
                diagnostics.push(Diagnostic::missing_string_field(field, Some(field_span)));
                Type::Unknown
            }
        },
        Type::Unknown => Type::Unknown,
        Type::Option(inner) => {
            diagnostics.push(Diagnostic::nullable_field_access(
                ty.display(),
                field,
                Some(field_span),
            ));
            let _ = inner;
            Type::Unknown
        }
        Type::Module(_) => {
            diagnostics.push(Diagnostic::module_value_field(field, Some(field_span)));
            Type::Unknown
        }
        other => {
            diagnostics.push(Diagnostic::missing_type_field(
                other.display(),
                field,
                Some(field_span),
            ));
            Type::Unknown
        }
    }
}

pub(crate) fn analyze_match_pattern(
    pattern: &syntax::MatchPatternSyntax,
    value_ty: &Type,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> MatchPattern {
    match pattern {
        syntax::MatchPatternSyntax::Wildcard(span) => MatchPattern::Wildcard(*span),
        syntax::MatchPatternSyntax::Binding(name, span) => {
            MatchPattern::Binding(Box::new(Binding {
                name: name.clone(),
                definition_span: *span,
                note: None,
                ty: value_ty.clone(),
                reassignable: false,
                mutable: false,
            }))
        }
        syntax::MatchPatternSyntax::TagVariant {
            name,
            payload,
            span,
        } => analyze_tag_variant_pattern(
            name,
            payload.as_deref(),
            *span,
            value_ty,
            struct_table,
            diagnostics,
        ),
        syntax::MatchPatternSyntax::OptionNone(span) => {
            if !matches!(value_ty, Type::Option(_) | Type::Unknown) {
                diagnostics.push(Diagnostic::option_none_pattern_mismatch(
                    value_ty.display(),
                    Some(*span),
                ));
            }
            MatchPattern::OptionNone(*span)
        }
        syntax::MatchPatternSyntax::OptionSome { payload, span } => {
            let inner_ty = match value_ty {
                Type::Option(inner) => inner.as_ref().clone(),
                Type::Unknown => Type::Unknown,
                other => {
                    diagnostics.push(Diagnostic::option_some_pattern_mismatch(
                        other.display(),
                        Some(*span),
                    ));
                    Type::Unknown
                }
            };
            let payload = analyze_match_pattern(payload, &inner_ty, struct_table, diagnostics);
            MatchPattern::OptionSome {
                payload: Box::new(payload),
                span: *span,
            }
        }
        syntax::MatchPatternSyntax::Struct { fields, span } => {
            analyze_struct_pattern(fields, *span, value_ty, struct_table, diagnostics)
        }
        syntax::MatchPatternSyntax::Int(value, span) => {
            if !types_compatible_with_value(value_ty, &Type::ConstInt, Some(&Value::Int(*value))) {
                diagnostics.push(Diagnostic::int_pattern_mismatch(
                    (*value).into(),
                    value_ty.display(),
                    Some(*span),
                ));
            }
            MatchPattern::Int(*value, *span)
        }
        syntax::MatchPatternSyntax::IntRange {
            start,
            end,
            inclusive,
            span,
        } => analyze_integer_range_pattern(*start, *end, *inclusive, *span, value_ty, diagnostics),
        syntax::MatchPatternSyntax::Bool(value, span) => {
            if *value_ty != Type::Bool && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::bool_pattern_mismatch(
                    value_ty.display(),
                    Some(*span),
                ));
            }
            MatchPattern::Bool(*value, *span)
        }
        syntax::MatchPatternSyntax::String(value, span) => {
            if *value_ty != Type::String && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::string_pattern_mismatch(
                    value_ty.display(),
                    Some(*span),
                ));
            }
            MatchPattern::String(value.clone(), *span)
        }
    }
}

fn analyze_struct_pattern(
    fields: &[syntax::StructPatternFieldSyntax],
    span: Span,
    value_ty: &Type,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> MatchPattern {
    let mut seen = HashSet::new();
    let fields = fields
        .iter()
        .map(|field| {
            if !seen.insert(field.name.as_str()) {
                diagnostics.push(Diagnostic::duplicate_struct_field(
                    &field.name,
                    Some(field.name_span),
                ));
            }
            let field_ty = lookup_field_type(
                value_ty,
                &field.name,
                field.name_span,
                struct_table,
                diagnostics,
            );
            StructPatternField {
                name: field.name.clone(),
                name_span: field.name_span,
                pattern: analyze_match_pattern(
                    &field.pattern,
                    &field_ty,
                    struct_table,
                    diagnostics,
                ),
            }
        })
        .collect();
    MatchPattern::Struct { fields, span }
}

fn analyze_integer_range_pattern(
    start: i64,
    end: i64,
    inclusive: bool,
    span: Span,
    value_ty: &Type,
    diagnostics: &mut Vec<Diagnostic>,
) -> MatchPattern {
    if !types_compatible_with_value(value_ty, &Type::ConstInt, Some(&Value::Int(start)))
        || !types_compatible_with_value(value_ty, &Type::ConstInt, Some(&Value::Int(end)))
    {
        diagnostics.push(Diagnostic::int_pattern_mismatch(
            start.into(),
            value_ty.display(),
            Some(span),
        ));
    }
    if start > end || (start == end && !inclusive) {
        diagnostics.push(Diagnostic::invalid_match_range(
            format!("{start}..{}{end}", if inclusive { "=" } else { "<" }),
            Some(span),
        ));
    }
    MatchPattern::IntRange {
        start,
        end,
        inclusive,
        span,
    }
}

fn analyze_tag_variant_pattern(
    name: &str,
    payload: Option<&syntax::MatchPatternSyntax>,
    span: Span,
    value_ty: &Type,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> MatchPattern {
    if let Some(owner_name) = target_variant_owner(value_ty) {
        let known = tagged_variant_names(value_ty, struct_table)
            .unwrap_or_default()
            .into_iter()
            .any(|variant| variant == name);
        if !known {
            diagnostics.push(Diagnostic::unknown_target_variant(
                owner_name,
                name,
                Some(span),
            ));
        }
        if payload.is_some() {
            diagnostics.push(Diagnostic::target_variant_unexpected_capture(
                name,
                Some(span),
            ));
        }
        return MatchPattern::TagVariant {
            name: name.to_string(),
            payload: None,
            span,
        };
    }

    let (variant_ty, tag_name) =
        resolve_variant_pattern_type(name, span, value_ty, struct_table, diagnostics);
    if matches!(variant_ty, Type::Unit) && payload.is_some() {
        diagnostics.push(Diagnostic::tag_variant_pattern_unexpected_capture(
            tag_name.unwrap_or("tag"),
            name,
            Some(span),
        ));
    }
    if !matches!(variant_ty, Type::Unit | Type::Unknown) && payload.is_none() {
        diagnostics.push(Diagnostic::tag_variant_pattern_missing_capture(
            tag_name.unwrap_or("tag"),
            name,
            Some(span),
        ));
    }
    let payload = payload.map(|payload| {
        Box::new(analyze_match_pattern(
            payload,
            &variant_ty,
            struct_table,
            diagnostics,
        ))
    });
    MatchPattern::TagVariant {
        name: name.to_string(),
        payload,
        span,
    }
}

fn target_variant_owner(value_ty: &Type) -> Option<&'static str> {
    match value_ty {
        Type::TargetKind => Some("target kind"),
        Type::TargetArch => Some("target arch"),
        Type::TargetOs => Some("target os"),
        _ => None,
    }
}

fn resolve_variant_pattern_type<'a>(
    name: &str,
    span: Span,
    value_ty: &'a Type,
    struct_table: &'a StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<&'a str>) {
    if matches!(value_ty, Type::Unknown) {
        return (Type::Unknown, None);
    }
    match tagged_variant_payload_type(value_ty, name, struct_table) {
        Ok(Some((payload_ty, owner_name))) => (payload_ty.clone(), Some(owner_name)),
        Ok(None) => {
            diagnostics.push(Diagnostic::invalid_variant_pattern(
                name,
                value_ty.display(),
                Some(span),
            ));
            (Type::Unknown, None)
        }
        Err(owner_name) => {
            if owner_name == "error union" {
                diagnostics.push(Diagnostic::unknown_error_variant(name, Some(span)));
            } else {
                diagnostics.push(Diagnostic::unknown_tag_variant(
                    owner_name,
                    name,
                    Some(span),
                ));
            }
            (Type::Unknown, Some(owner_name))
        }
    }
}

pub(crate) fn match_is_exhaustive(
    value_ty: &Type,
    arms: &[MatchArm],
    struct_table: &StructTable,
) -> bool {
    let mut saw_wildcard = false;
    let mut saw_true = false;
    let mut saw_false = false;
    let mut saw_option_none = false;
    let mut saw_option_some = false;
    let mut seen_tag_variants = HashSet::new();

    for arm in arms {
        if arm.guard.is_some() {
            continue;
        }
        match &arm.pattern {
            MatchPattern::Wildcard(_) | MatchPattern::Binding(_) => saw_wildcard = true,
            MatchPattern::Bool(true, _) => saw_true = true,
            MatchPattern::Bool(false, _) => saw_false = true,
            MatchPattern::OptionNone(_) => saw_option_none = true,
            MatchPattern::OptionSome { payload, .. } => {
                saw_option_some |= recursive_pattern_is_irrefutable(payload);
            }
            MatchPattern::TagVariant { name, payload, .. } => {
                if payload
                    .as_deref()
                    .is_none_or(recursive_pattern_is_irrefutable)
                {
                    seen_tag_variants.insert(name.clone());
                }
            }
            MatchPattern::Struct { fields, .. } => {
                saw_wildcard |= fields
                    .iter()
                    .all(|field| recursive_pattern_is_irrefutable(&field.pattern));
            }
            MatchPattern::Int(_, _)
            | MatchPattern::IntRange { .. }
            | MatchPattern::String(_, _) => {}
        }
    }

    PatternCoverage {
        saw_wildcard,
        saw_true,
        saw_false,
        saw_option_none,
        saw_option_some,
        seen_tag_variants: &seen_tag_variants,
    }
    .covers(value_ty, struct_table)
}

fn recursive_pattern_is_irrefutable(pattern: &MatchPattern) -> bool {
    match pattern {
        MatchPattern::Wildcard(_) | MatchPattern::Binding(_) => true,
        MatchPattern::Struct { fields, .. } => fields
            .iter()
            .all(|field| recursive_pattern_is_irrefutable(&field.pattern)),
        MatchPattern::Int(_, _)
        | MatchPattern::IntRange { .. }
        | MatchPattern::Bool(_, _)
        | MatchPattern::String(_, _)
        | MatchPattern::TagVariant { .. }
        | MatchPattern::OptionNone(_)
        | MatchPattern::OptionSome { .. } => false,
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each boolean records an independent exhaustiveness fact"
)]
pub(crate) struct PatternCoverage<'a> {
    pub(crate) saw_wildcard: bool,
    pub(crate) saw_true: bool,
    pub(crate) saw_false: bool,
    pub(crate) saw_option_none: bool,
    pub(crate) saw_option_some: bool,
    pub(crate) seen_tag_variants: &'a HashSet<String>,
}

impl PatternCoverage<'_> {
    pub(crate) fn covers(&self, value_ty: &Type, struct_table: &StructTable) -> bool {
        self.saw_wildcard
            || (matches!(value_ty, Type::Bool) && self.saw_true && self.saw_false)
            || (matches!(value_ty, Type::Option(_)) && self.saw_option_none && self.saw_option_some)
            || tagged_variant_names(value_ty, struct_table).is_some_and(|variant_names| {
                variant_names
                    .into_iter()
                    .all(|variant_name| self.seen_tag_variants.contains(variant_name))
            })
    }
}

pub(crate) fn tagged_variant_payload_type<'a>(
    value_ty: &'a Type,
    variant_name: &str,
    struct_table: &'a StructTable,
) -> Result<Option<(&'a Type, &'a str)>, &'a str> {
    match value_ty {
        Type::ErrorUnion { error, payload } => match variant_name {
            "err" => Ok(Some((error.as_ref(), "error union"))),
            "ok" => Ok(Some((payload.as_ref(), "error union"))),
            _ => Err("error union"),
        },
        Type::TargetKind => match variant_name {
            "native" | "javascript" => Ok(Some((&Type::Unit, "target kind"))),
            _ => Err("target kind"),
        },
        Type::TargetArch => match variant_name {
            "none" | "x86_64" | "aarch64" => Ok(Some((&Type::Unit, "target arch"))),
            _ => Err("target arch"),
        },
        Type::TargetOs => match variant_name {
            "none" | "linux" => Ok(Some((&Type::Unit, "target os"))),
            _ => Err("target os"),
        },
        Type::Aggregate(tag) => match struct_table.get_aggregate(tag) {
            Some(info) if matches!(info.kind, AggregateKind::Tag) => {
                match info.fields.get(variant_name) {
                    Some(field) => Ok(Some((&field.ty, tag.name.as_ref()))),
                    None => Err(tag.name.as_ref()),
                }
            }
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

pub(crate) fn tagged_variant_names<'a>(
    value_ty: &'a Type,
    struct_table: &'a StructTable,
) -> Option<Vec<&'a str>> {
    match value_ty {
        Type::ErrorUnion { .. } => Some(vec!["err", "ok"]),
        Type::TargetKind => Some(vec!["native", "javascript"]),
        Type::TargetArch => Some(vec!["none", "x86_64", "aarch64"]),
        Type::TargetOs => Some(vec!["none", "linux"]),
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .filter(|info| matches!(info.kind, AggregateKind::Tag))
            .map(|info| info.fields.keys().map(String::as_str).collect()),
        _ => None,
    }
}
