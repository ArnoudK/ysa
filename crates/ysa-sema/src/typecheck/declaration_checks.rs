use super::{AggregateKind, DeclHead, Diagnostic, HashSet, ParamMode, ProcHead, StructTable, Type};

pub(super) fn validate_flags_declarations(heads: &[DeclHead]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for head in heads {
        let DeclHead::Struct(item) = head else {
            continue;
        };
        let AggregateKind::Flags(repr) = item.kind else {
            continue;
        };
        if repr == crate::UnsignedRepr::Invalid {
            diagnostics.push(Diagnostic::invalid_flags(
                "flags backing type must be `u8`, `u16`, `u32`, or `u64`",
                Some(item.source_name.span),
            ));
            continue;
        }
        if u32::try_from(item.fields.len()).map_or(true, |count| count > repr.bit_width()) {
            diagnostics.push(Diagnostic::invalid_flags(
                format!(
                    "flags `{}` declares {} members but `{}` provides only {} bits",
                    item.name,
                    item.fields.len(),
                    repr.storage_type().display(),
                    repr.bit_width()
                ),
                Some(item.source_name.span),
            ));
        }
        let mut names = HashSet::new();
        for field in &item.fields {
            if !names.insert(field.name.as_str()) {
                diagnostics.push(Diagnostic::invalid_flags(
                    format!("duplicate flag member `{}`", field.name),
                    Some(field.definition_span),
                ));
            }
        }
    }
    diagnostics
}

/// Checks the tags that declare a representation: an unsigned integer that
/// numbers every variant, and no payloads.
pub(super) fn validate_tag_reprs(heads: &[DeclHead]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for head in heads {
        let DeclHead::Struct(item) = head else {
            continue;
        };
        let AggregateKind::Tag(Some(repr)) = item.kind else {
            continue;
        };
        if repr == crate::UnsignedRepr::Invalid {
            diagnostics.push(Diagnostic::invalid_tag(
                format!(
                    "tag `{}` must be represented by `u8`, `u16`, `u32`, or `u64`",
                    item.name
                ),
                Some(item.source_name.span),
            ));
            continue;
        }
        if !repr.holds_variant_count(item.fields.len()) {
            diagnostics.push(Diagnostic::invalid_tag(
                format!(
                    "tag `{}` declares {} variants, more than `{}` can number",
                    item.name,
                    item.fields.len(),
                    repr.storage_type().display()
                ),
                Some(item.source_name.span),
            ));
        }
        for variant in &item.fields {
            if variant.ty != Type::Unit {
                diagnostics.push(Diagnostic::invalid_tag(
                    format!(
                        "variant `{}` carries a payload, but tag `{}` declares a representation; its variants must be payloadless",
                        variant.name, item.name
                    ),
                    Some(variant.definition_span),
                ));
            }
        }
    }
    diagnostics
}

pub(super) fn validate_opaque_proc_signatures(
    heads: &[DeclHead],
    struct_table: &StructTable,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut validate_proc = |proc: &ProcHead| {
        for param in &proc.params {
            if param.mode == ParamMode::Runtime
                && let Some(name) = direct_opaque_name(&param.binding.ty, struct_table)
            {
                diagnostics.push(Diagnostic::opaque_operation(
                    name,
                    "use as a by-value runtime parameter",
                    Some(param.binding.definition_span),
                ));
            }
        }
        if let Some(name) = direct_opaque_name(&proc.return_type, struct_table) {
            diagnostics.push(Diagnostic::opaque_operation(
                name,
                "use as a by-value runtime return type",
                Some(proc.source_name.span),
            ));
        }
    };
    for head in heads {
        match head {
            DeclHead::Proc(proc) => validate_proc(proc),
            DeclHead::Protocol(protocol) => {
                for method in &protocol.methods {
                    validate_proc(method);
                }
            }
            DeclHead::Struct(_) | DeclHead::Const(_) => {}
        }
    }
    diagnostics
}

fn direct_opaque_name(ty: &Type, struct_table: &StructTable) -> Option<String> {
    match ty {
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .filter(|info| matches!(info.kind, AggregateKind::Opaque))
            .map(|info| info.name.clone()),
        Type::Option(inner) | Type::Atomic(inner) | Type::FixedArray { element: inner, .. } => {
            direct_opaque_name(inner, struct_table)
        }
        Type::ErrorUnion { error, payload } => direct_opaque_name(error, struct_table)
            .or_else(|| direct_opaque_name(payload, struct_table)),
        _ => None,
    }
}

pub(super) fn validate_protocol_constraints(heads: &[DeclHead]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for head in heads {
        match head {
            DeclHead::Protocol(protocol) => {
                for method in &protocol.methods {
                    validate_protocol_constraints_for_proc(method, &mut diagnostics);
                }
            }
            DeclHead::Proc(proc) => validate_protocol_constraints_for_proc(proc, &mut diagnostics),
            DeclHead::Struct(_) | DeclHead::Const(_) => {}
        }
    }
    diagnostics
}

fn validate_protocol_constraints_for_proc(proc: &ProcHead, diagnostics: &mut Vec<Diagnostic>) {
    for param in &proc.params {
        for constraint in &param.constraints {
            if param.binding.ty != Type::Type {
                diagnostics.push(Diagnostic::protocol_constraint_requires_type_param(
                    constraint.protocol_name.clone(),
                    Some(param.name.span),
                ));
            }
            if constraint.protocol_decl_id.is_none() {
                diagnostics.push(Diagnostic::unknown_protocol(
                    constraint.protocol_name.clone(),
                    Some(constraint.name.span),
                ));
            }
        }
    }
}
