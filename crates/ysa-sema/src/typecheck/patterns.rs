use super::types::types_compatible_with_value;
use super::*;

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
                    AggregateKind::Tag => None,
                })
        }
        _ => None,
    }
}

pub(crate) fn lookup_field_type(
    ty: &Type,
    field: &str,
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
                diagnostics.push(Diagnostic::error(
                    format!("Target has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .and_then(|info| match info.kind {
                AggregateKind::Struct => info.fields.get(field).map(|field| field.ty.clone()),
                AggregateKind::Tag => {
                    diagnostics.push(Diagnostic::error(
                        format!("tag `{}` has no value field `{field}`", aggregate.name),
                        None,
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
                element: element.clone(),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            },
            _ => {
                diagnostics.push(Diagnostic::error(
                    format!("slice has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::UnknownArray { .. } => {
            diagnostics.push(Diagnostic::error(
                format!(
                    "unknown-length array view `[*]T` has no field `{field}`; `[*]T` is not a pointer and only supports indexing"
                ),
                None,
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
                diagnostics.push(Diagnostic::error(
                    format!("string has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::Unknown => Type::Unknown,
        Type::Option(inner) => {
            diagnostics.push(Diagnostic::error(
                format!(
                    "nullable `{}` has no field `{field}`; handle it with `match` first",
                    ty.display()
                ),
                None,
            ));
            let _ = inner;
            Type::Unknown
        }
        Type::Module(_) => {
            diagnostics.push(Diagnostic::error(
                format!("module containers have no value field `{field}`"),
                None,
            ));
            Type::Unknown
        }
        other => {
            diagnostics.push(Diagnostic::error(
                format!("type `{}` has no field `{field}`", other.display()),
                None,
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
        syntax::MatchPatternSyntax::TagVariant {
            name,
            binding,
            span,
        } => {
            if matches!(
                value_ty,
                Type::TargetKind | Type::TargetArch | Type::TargetOs
            ) {
                let owner_name = match value_ty {
                    Type::TargetKind => "target kind",
                    Type::TargetArch => "target arch",
                    Type::TargetOs => "target os",
                    _ => unreachable!(),
                };
                let known = tagged_variant_names(value_ty, struct_table)
                    .unwrap_or_default()
                    .into_iter()
                    .any(|variant| variant == name.as_str());
                if !known && !matches!(value_ty, Type::Unknown) {
                    diagnostics.push(Diagnostic::error(
                        format!("{owner_name} has no variant `{name}`"),
                        Some(*span),
                    ));
                }
                if binding.is_some() {
                    diagnostics.push(Diagnostic::error(
                        format!(
                            "`.{name}` has no payload; target selector variants cannot capture"
                        ),
                        Some(*span),
                    ));
                }
                return MatchPattern::TagVariant {
                    name: name.clone(),
                    binding: None,
                    span: *span,
                };
            }
            let (variant_ty, tag_name) = if matches!(value_ty, Type::Unknown) {
                (Type::Unknown, None)
            } else {
                match tagged_variant_payload_type(value_ty, name, struct_table) {
                    Ok(Some((payload_ty, owner_name))) => (payload_ty.clone(), Some(owner_name)),
                    Ok(None) => {
                        diagnostics.push(Diagnostic::error(
                            format!(
                                "variant pattern `.{name}` is not compatible with `{}`",
                                value_ty.display()
                            ),
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                    Err(owner_name) => {
                        let message = if owner_name == "error union" {
                            format!("error union has no variant `{name}`")
                        } else {
                            format!("tag `{owner_name}` has no variant `{name}`")
                        };
                        diagnostics.push(Diagnostic::error(message, Some(*span)));
                        (Type::Unknown, Some(owner_name))
                    }
                }
            };
            if matches!(variant_ty, Type::Unit) && binding.is_some() {
                let tag_prefix = tag_name.unwrap_or("tag");
                diagnostics.push(Diagnostic::error(
                    format!("tag variant `{tag_prefix}.{name}` has no payload; use `.{name}`"),
                    Some(*span),
                ));
            }
            if !matches!(variant_ty, Type::Unit | Type::Unknown) && binding.is_none() {
                let tag_prefix = tag_name.unwrap_or("tag");
                diagnostics.push(Diagnostic::error(
                    format!(
                        "tag variant `{tag_prefix}.{name}` requires a capture like `.{name} |value|`"
                    ),
                    Some(*span),
                ));
            }
            let binding = match binding {
                Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) => None,
                Some(syntax::OptionPatternBindingSyntax::Name(binding_name, binding_span)) => {
                    Some(Binding {
                        name: binding_name.clone(),
                        definition_span: *binding_span,
                        note: None,
                        ty: variant_ty,
                        reassignable: false,
                        mutable: false,
                    })
                }
                None => None,
            };
            MatchPattern::TagVariant {
                name: name.clone(),
                binding,
                span: *span,
            }
        }
        syntax::MatchPatternSyntax::OptionNone(span) => {
            if !matches!(value_ty, Type::Option(_) | Type::Unknown) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "`None` match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::OptionNone(*span)
        }
        syntax::MatchPatternSyntax::OptionSome { binding, span } => {
            let inner_ty = match value_ty {
                Type::Option(inner) => inner.as_ref().clone(),
                Type::Unknown => Type::Unknown,
                other => {
                    diagnostics.push(Diagnostic::error(
                        format!(
                            "`Some(...)` match pattern is not compatible with `{}`",
                            other.display()
                        ),
                        Some(*span),
                    ));
                    Type::Unknown
                }
            };
            let binding = match binding {
                syntax::OptionPatternBindingSyntax::Wildcard(_) => None,
                syntax::OptionPatternBindingSyntax::Name(name, binding_span) => Some(Binding {
                    name: name.clone(),
                    definition_span: *binding_span,
                    note: None,
                    ty: inner_ty,
                    reassignable: false,
                    mutable: false,
                }),
            };
            MatchPattern::OptionSome {
                binding,
                span: *span,
            }
        }
        syntax::MatchPatternSyntax::Int(value, span) => {
            if !types_compatible_with_value(value_ty, &Type::ConstInt, Some(&Value::Int(*value))) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "match pattern `{value}` is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::Int(*value, *span)
        }
        syntax::MatchPatternSyntax::Bool(value, span) => {
            if *value_ty != Type::Bool && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "boolean match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::Bool(*value, *span)
        }
        syntax::MatchPatternSyntax::String(value, span) => {
            if *value_ty != Type::String && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "string match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::String(value.clone(), *span)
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
        match &arm.pattern {
            MatchPattern::Wildcard(_) => saw_wildcard = true,
            MatchPattern::Bool(true, _) => saw_true = true,
            MatchPattern::Bool(false, _) => saw_false = true,
            MatchPattern::OptionNone(_) => saw_option_none = true,
            MatchPattern::OptionSome { .. } => saw_option_some = true,
            MatchPattern::TagVariant { name, .. } => {
                seen_tag_variants.insert(name.clone());
            }
            MatchPattern::Int(_, _) | MatchPattern::String(_, _) => {}
        }
    }

    patterns_cover_type(
        value_ty,
        saw_wildcard,
        saw_true,
        saw_false,
        saw_option_none,
        saw_option_some,
        &seen_tag_variants,
        struct_table,
    )
}

pub(crate) fn patterns_cover_type(
    value_ty: &Type,
    saw_wildcard: bool,
    saw_true: bool,
    saw_false: bool,
    saw_option_none: bool,
    saw_option_some: bool,
    seen_tag_variants: &HashSet<String>,
    struct_table: &StructTable,
) -> bool {
    saw_wildcard
        || (matches!(value_ty, Type::Bool) && saw_true && saw_false)
        || (matches!(value_ty, Type::Option(_)) && saw_option_none && saw_option_some)
        || tagged_variant_names(value_ty, struct_table).is_some_and(|variant_names| {
            variant_names
                .into_iter()
                .all(|variant_name| seen_tag_variants.contains(variant_name))
        })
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
