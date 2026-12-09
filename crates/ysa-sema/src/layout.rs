use std::collections::HashMap;

use crate::{
    AggregateKey, AggregateKind, Decl, DeclHead, ElaboratedModule, FieldLayout, SemanticModule,
    StructDecl, StructInfo, StructLayout, StructTable, TargetLayout, Type, TypeLayout,
    normalize_decl_heads,
};
use ysa_diagnostics::{Diagnostic, Span};

/// Public collect struct table from heads semantic operation.
pub fn collect_struct_table_from_heads<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> StructTable {
    collect_struct_table_from_decls(&collect_struct_decls(heads), &StructTable::default())
}

/// Collects local aggregate layouts while resolving nested imported aggregates.
pub fn collect_struct_table_from_heads_with_imports<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
    imported: &StructTable,
) -> StructTable {
    collect_struct_table_from_decls(&collect_struct_decls(heads), imported)
}

/// Public source module struct table semantic operation.
#[must_use]
pub fn source_module_struct_table(module: &SemanticModule) -> StructTable {
    struct_table_from_decls(module.decls.iter())
}

/// Public struct table from decls semantic operation.
pub fn struct_table_from_decls<'a>(decls: impl IntoIterator<Item = &'a Decl>) -> StructTable {
    let struct_decls = collect_struct_decls_from_decls(decls);
    collect_struct_table_from_decls(&struct_decls, &StructTable::default())
}

/// Collects declaration layouts while resolving nested imported aggregates.
pub fn struct_table_from_decls_with_imports<'a>(
    decls: impl IntoIterator<Item = &'a Decl>,
    imported: &StructTable,
) -> StructTable {
    let struct_decls = collect_struct_decls_from_decls(decls);
    collect_struct_table_from_decls(&struct_decls, imported)
}

/// Public extend struct table from decls semantic operation.
pub fn extend_struct_table_from_decls<'a>(
    table: &mut StructTable,
    decls: impl IntoIterator<Item = &'a Decl>,
) {
    let additions = collect_struct_table_from_decls(&collect_struct_decls_from_decls(decls), table);
    table.extend_from(&additions);
}

fn collect_struct_decls_from_decls<'a>(
    decls: impl IntoIterator<Item = &'a Decl>,
) -> HashMap<AggregateKey, StructDecl> {
    decls
        .into_iter()
        .filter_map(|decl| match decl {
            Decl::Struct(item) => Some((
                AggregateKey {
                    module: item.canonical_path.module.clone(),
                    decl_id: item.decl_id,
                    generated_identity: item.generated_identity.clone(),
                },
                item.as_ref().clone(),
            )),
            Decl::Protocol(_) | Decl::Const(_) | Decl::Proc(_) => None,
        })
        .collect()
}

fn collect_struct_table_from_decls(
    struct_decls: &HashMap<AggregateKey, StructDecl>,
    imported: &StructTable,
) -> StructTable {
    let mut layouts = HashMap::new();
    let mut visiting = Vec::new();

    let mut table = StructTable::default();
    for (key, item) in struct_decls {
        let Ok(layout) = compute_struct_layout(
            key,
            struct_decls,
            &mut layouts,
            &mut visiting,
            default_target_layout(),
            imported,
        ) else {
            continue;
        };
        table.insert(StructInfo {
            name: item.name.to_string(),
            decl_id: item.decl_id,
            container_id: item.container_id,
            canonical_path: item.canonical_path.clone(),
            generated_identity: item.generated_identity.clone(),
            definition_span: item.source_name.span,
            kind: item.kind,
            fields: item
                .fields
                .iter()
                .map(|field| (field.name.clone(), field.clone()))
                .collect(),
            layout,
        });
    }
    table
}

/// Public validate struct layouts from heads semantic operation.
pub fn validate_struct_layouts_from_heads<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> Vec<Diagnostic> {
    validate_struct_layouts_from_heads_with_imports(heads, &StructTable::default())
}

/// Validates local layouts with imported aggregate layouts available.
pub fn validate_struct_layouts_from_heads_with_imports<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
    imported: &StructTable,
) -> Vec<Diagnostic> {
    let struct_decls = collect_struct_decls(heads);
    let mut layouts = HashMap::new();
    let mut visiting = Vec::new();
    let mut diagnostics = Vec::new();

    for (key, decl) in &struct_decls {
        if let Some(diagnostic) = unknown_field_type(decl) {
            diagnostics.push(diagnostic);
            continue;
        }
        if let Err(error) = compute_struct_layout(
            key,
            &struct_decls,
            &mut layouts,
            &mut visiting,
            default_target_layout(),
            imported,
        ) {
            diagnostics.extend(error.into_diagnostic(decl));
        }
    }

    diagnostics
}

fn collect_struct_decls<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> HashMap<AggregateKey, StructDecl> {
    heads
        .into_iter()
        .filter_map(|head| match head {
            DeclHead::Struct(item) => Some((
                AggregateKey {
                    module: item.canonical_path.module.clone(),
                    decl_id: item.decl_id,
                    generated_identity: item.generated_identity.clone(),
                },
                item.as_ref().clone(),
            )),
            DeclHead::Protocol(_) | DeclHead::Const(_) | DeclHead::Proc(_) => None,
        })
        .collect()
}

/// Public elaborated heads semantic operation.
#[must_use]
pub fn elaborated_heads(module: &ElaboratedModule) -> Vec<DeclHead> {
    let mut heads = module.source_heads.clone();
    heads.extend(module.generated_decls.iter().map(|decl| decl.head.clone()));
    normalize_decl_heads(&mut heads);
    heads
}

/// Public default target layout semantic operation.
#[must_use]
pub fn default_target_layout() -> TargetLayout {
    TargetLayout {
        pointer_size: 8,
        pointer_align: 8,
        isize_size: 8,
        isize_align: 8,
    }
}

/// Public layout of type semantic operation.
#[must_use]
pub fn layout_of_type(
    ty: &Type,
    structs: &StructTable,
    target: TargetLayout,
) -> Option<TypeLayout> {
    match ty {
        Type::Type
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
        | Type::Module(_)
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Unknown => None,
        Type::Bool | Type::I8 | Type::U8 => Some(TypeLayout { size: 1, align: 1 }),
        Type::I16 | Type::U16 => Some(TypeLayout { size: 2, align: 2 }),
        Type::I32 | Type::U32 | Type::F32 => Some(TypeLayout { size: 4, align: 4 }),
        Type::I64 | Type::U64 | Type::F64 => Some(TypeLayout { size: 8, align: 8 }),
        Type::USize | Type::ISize => Some(TypeLayout {
            size: target.isize_size,
            align: target.isize_align,
        }),
        Type::Flags { repr, .. } => layout_of_type(&repr.storage_type(), structs, target),
        Type::Option(inner) => {
            let payload = layout_of_type(inner, structs, target)?;
            let tag = TypeLayout { size: 1, align: 1 };
            let payload_offset = align_to(tag.size, payload.align);
            Some(TypeLayout {
                size: align_to(payload_offset + payload.size, payload.align.max(tag.align)),
                align: payload.align.max(tag.align),
            })
        }
        Type::ErrorUnion { error, payload } => {
            let error = layout_of_type(error, structs, target)?;
            let payload = layout_of_type(payload, structs, target)?;
            let tag = TypeLayout { size: 1, align: 1 };
            let error_offset = align_to(tag.size, error.align);
            let payload_offset = align_to(error_offset + error.size, payload.align);
            let align = tag.align.max(error.align).max(payload.align);
            Some(TypeLayout {
                size: align_to(payload_offset + payload.size, align),
                align,
            })
        }
        Type::Atomic(inner) => layout_of_type(inner, structs, target),
        Type::Pointer { .. } | Type::UnknownArray { .. } => Some(TypeLayout {
            size: target.pointer_size,
            align: target.pointer_align,
        }),
        Type::Proc { .. } | Type::DynamicProtocol(_) => Some(TypeLayout {
            size: target.pointer_size.saturating_mul(2),
            align: target.pointer_align,
        }),
        Type::FixedArray { element, len } => {
            let element = layout_of_type(element, structs, target)?;
            Some(TypeLayout {
                size: element.size.saturating_mul(*len),
                align: element.align,
            })
        }
        Type::Slice { .. } | Type::String => Some(TypeLayout {
            size: 16,
            align: target.pointer_align.max(8),
        }),
        Type::Aggregate(aggregate) => structs.get_aggregate(aggregate).and_then(|item| {
            (!matches!(item.kind, AggregateKind::Opaque)).then_some(TypeLayout {
                size: item.layout.size,
                align: item.layout.align,
            })
        }),
    }
}

fn compute_struct_layout(
    key: &AggregateKey,
    decls: &HashMap<AggregateKey, StructDecl>,
    layouts: &mut HashMap<AggregateKey, StructLayout>,
    visiting: &mut Vec<AggregateKey>,
    target: TargetLayout,
    imported: &StructTable,
) -> Result<StructLayout, LayoutError> {
    if let Some(layout) = layouts.get(key) {
        return Ok(layout.clone());
    }
    if visiting.contains(key) {
        let struct_name = decls
            .get(key)
            .map_or_else(|| display_layout_key(key), |decl| decl.name.to_string());
        return Err(LayoutError::Recursive { struct_name });
    }
    let Some(decl) = decls.get(key) else {
        return imported
            .get_by_id(&key.module, key.decl_id)
            .map(|info| info.layout.clone())
            .ok_or_else(|| LayoutError::MissingDecl {
                struct_name: display_layout_key(key),
            });
    };
    if matches!(decl.kind, AggregateKind::Opaque) {
        let layout = StructLayout {
            size: 0,
            align: 1,
            fields: Vec::new(),
        };
        layouts.insert(key.clone(), layout.clone());
        return Ok(layout);
    }
    if let AggregateKind::Flags(repr) = decl.kind {
        let storage = layout_of_type(&repr.storage_type(), imported, target)
            .unwrap_or(TypeLayout { size: 0, align: 1 });
        let layout = StructLayout {
            size: storage.size,
            align: storage.align,
            fields: decl
                .fields
                .iter()
                .enumerate()
                .map(|(bit, field)| FieldLayout {
                    name: field.name.clone(),
                    offset: bit as u64,
                    size: 0,
                    align: 1,
                })
                .collect(),
        };
        layouts.insert(key.clone(), layout.clone());
        return Ok(layout);
    }
    if matches!(decl.kind, AggregateKind::Union) && decl.fields.is_empty() {
        return Err(LayoutError::EmptyUnion {
            union_name: decl.name.to_string(),
            span: decl.source_name.span,
        });
    }
    if let Some(field) = decl.fields.iter().find(|field| {
        matches!(decl.kind, AggregateKind::Union) && !is_supported_union_member(&field.ty)
    }) {
        return Err(LayoutError::UnsupportedUnionMember {
            union_name: decl.name.to_string(),
            field_name: field.name.clone(),
            member_type: field.ty.display(),
            span: field.definition_span,
        });
    }
    visiting.push(key.clone());
    let layout = layout_struct_fields(decl, decls, layouts, visiting, target, imported);
    visiting.pop();
    let layout = layout?;
    layouts.insert(key.clone(), layout.clone());
    Ok(layout)
}

/// Lays out the fields of `decl`, whose key is on top of `visiting`.
fn layout_struct_fields(
    decl: &StructDecl,
    decls: &HashMap<AggregateKey, StructDecl>,
    layouts: &mut HashMap<AggregateKey, StructLayout>,
    visiting: &mut Vec<AggregateKey>,
    target: TargetLayout,
    imported: &StructTable,
) -> Result<StructLayout, LayoutError> {
    let mut offset = 0u64;
    let mut max_align = 1u64;
    let mut field_layouts = Vec::new();

    if let Some(discriminant) = decl.kind.tag_discriminant(decl.fields.len()) {
        let width = u64::from(discriminant.bit_width() / 8);
        let tag_layout = TypeLayout {
            size: width,
            align: width,
        };
        field_layouts.push(FieldLayout {
            name: "$tag".to_string(),
            offset: 0,
            size: tag_layout.size,
            align: tag_layout.align,
        });
        offset = tag_layout.size;
        max_align = tag_layout.align;
    }

    for field in &decl.fields {
        let field_layout = match compute_type_layout_from_decls(
            &field.ty, decls, layouts, visiting, target, imported,
        )? {
            Some(field_layout) => field_layout,
            None if matches!(decl.kind, AggregateKind::Tag(_))
                && matches!(field.ty, Type::Unit) =>
            {
                TypeLayout { size: 0, align: 1 }
            }
            None => {
                if let Some(opaque_name) = direct_opaque_name_from_decls(&field.ty, decls, imported)
                {
                    return Err(LayoutError::OpaqueField {
                        opaque_name,
                        field_name: field.name.clone(),
                    });
                }
                return Err(LayoutError::UnsupportedField {
                    struct_name: decl.name.to_string(),
                    field_name: field.name.clone(),
                });
            }
        };
        let field_offset = if matches!(decl.kind, AggregateKind::Union) {
            0
        } else {
            align_to(offset, field_layout.align)
        };
        field_layouts.push(FieldLayout {
            name: field.name.clone(),
            offset: field_offset,
            size: field_layout.size,
            align: field_layout.align,
        });
        offset = if matches!(decl.kind, AggregateKind::Union) {
            offset.max(field_layout.size)
        } else {
            field_offset + field_layout.size
        };
        max_align = max_align.max(field_layout.align);
    }

    Ok(StructLayout {
        size: align_to(offset, max_align),
        align: max_align,
        fields: field_layouts,
    })
}

fn is_supported_union_member(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Bool
            | Type::I8
            | Type::U8
            | Type::I16
            | Type::U16
            | Type::I32
            | Type::U32
            | Type::I64
            | Type::U64
            | Type::USize
            | Type::ISize
            | Type::F32
            | Type::F64
            | Type::Flags { .. }
    )
}

fn compute_type_layout_from_decls(
    ty: &Type,
    decls: &HashMap<AggregateKey, StructDecl>,
    layouts: &mut HashMap<AggregateKey, StructLayout>,
    visiting: &mut Vec<AggregateKey>,
    target: TargetLayout,
    imported: &StructTable,
) -> Result<Option<TypeLayout>, LayoutError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let Some(module_key) = aggregate.module_key.clone() else {
                return Err(LayoutError::UnknownType);
            };
            let key = AggregateKey {
                module: module_key,
                decl_id: aggregate.decl_id,
                generated_identity: aggregate.generated_identity.clone(),
            };
            if decls
                .get(&key)
                .is_some_and(|decl| matches!(decl.kind, AggregateKind::Opaque))
                || imported
                    .get_by_id(&key.module, key.decl_id)
                    .is_some_and(|info| matches!(info.kind, AggregateKind::Opaque))
            {
                return Ok(None);
            }
            let layout = compute_struct_layout(&key, decls, layouts, visiting, target, imported)?;
            Ok(Some(TypeLayout {
                size: layout.size,
                align: layout.align,
            }))
        }
        Type::Option(inner) => {
            let payload =
                compute_type_layout_from_decls(inner, decls, layouts, visiting, target, imported)?;
            let Some(payload) = payload else {
                return Ok(None);
            };
            let tag = TypeLayout { size: 1, align: 1 };
            let payload_offset = align_to(tag.size, payload.align);
            Ok(Some(TypeLayout {
                size: align_to(payload_offset + payload.size, payload.align.max(tag.align)),
                align: payload.align.max(tag.align),
            }))
        }
        Type::ErrorUnion { error, payload } => {
            let error =
                compute_type_layout_from_decls(error, decls, layouts, visiting, target, imported)?;
            let payload = compute_type_layout_from_decls(
                payload, decls, layouts, visiting, target, imported,
            )?;
            let (Some(error), Some(payload)) = (error, payload) else {
                return Ok(None);
            };
            let tag = TypeLayout { size: 1, align: 1 };
            let error_offset = align_to(tag.size, error.align);
            let payload_offset = align_to(error_offset + error.size, payload.align);
            let align = tag.align.max(error.align).max(payload.align);
            Ok(Some(TypeLayout {
                size: align_to(payload_offset + payload.size, align),
                align,
            }))
        }
        Type::FixedArray { element, len } => Ok(compute_type_layout_from_decls(
            element, decls, layouts, visiting, target, imported,
        )?
        .map(|element| TypeLayout {
            size: element.size.saturating_mul(*len),
            align: element.align,
        })),
        Type::Atomic(inner) => {
            compute_type_layout_from_decls(inner, decls, layouts, visiting, target, imported)
        }
        other => Ok(layout_of_type(other, &StructTable::default(), target)),
    }
}

fn direct_opaque_name_from_decls(
    ty: &Type,
    decls: &HashMap<AggregateKey, StructDecl>,
    imported: &StructTable,
) -> Option<String> {
    match ty {
        Type::Aggregate(aggregate) => {
            let module = aggregate.module_key.as_ref()?;
            let key = AggregateKey {
                module: module.clone(),
                decl_id: aggregate.decl_id,
                generated_identity: aggregate.generated_identity.clone(),
            };
            if let Some(decl) = decls.get(&key) {
                return matches!(decl.kind, AggregateKind::Opaque).then(|| decl.name.to_string());
            }
            imported
                .get_by_id(&key.module, key.decl_id)
                .and_then(|info| {
                    matches!(info.kind, AggregateKind::Opaque).then(|| info.name.clone())
                })
        }
        Type::Option(inner) | Type::Atomic(inner) | Type::FixedArray { element: inner, .. } => {
            direct_opaque_name_from_decls(inner, decls, imported)
        }
        Type::ErrorUnion { error, payload } => {
            direct_opaque_name_from_decls(error, decls, imported)
                .or_else(|| direct_opaque_name_from_decls(payload, decls, imported))
        }
        _ => None,
    }
}

fn display_layout_key(key: &AggregateKey) -> String {
    format!("{}::<decl:{}>", key.module.display(), key.decl_id.0)
}

fn align_to(value: u64, align: u64) -> u64 {
    if align == 0 {
        return value;
    }
    let mask = align - 1;
    (value + mask) & !mask
}

#[derive(Debug)]
enum LayoutError {
    Recursive {
        struct_name: String,
    },
    MissingDecl {
        struct_name: String,
    },
    /// A field names a type that resolved to no declaration. The struct whose
    /// field is written that way reports it; see [`unknown_field_type`].
    UnknownType,
    UnsupportedField {
        struct_name: String,
        field_name: String,
    },
    OpaqueField {
        opaque_name: String,
        field_name: String,
    },
    EmptyUnion {
        union_name: String,
        span: Span,
    },
    UnsupportedUnionMember {
        union_name: String,
        field_name: String,
        member_type: String,
        span: Span,
    },
}

impl LayoutError {
    /// The diagnostic for this error in `decl`'s layout, or `None` for an
    /// unknown field type, which the struct that writes it reports.
    fn into_diagnostic(self, decl: &StructDecl) -> Option<Diagnostic> {
        Some(match self {
            LayoutError::UnknownType => return None,
            LayoutError::Recursive { struct_name } => {
                Diagnostic::recursive_struct_layout(struct_name, Some(decl.source_name.span))
            }
            LayoutError::MissingDecl { struct_name } => {
                Diagnostic::missing_struct_layout_decl(struct_name, Some(decl.source_name.span))
            }
            LayoutError::UnsupportedField {
                struct_name,
                field_name,
            } => Diagnostic::unsupported_c_layout_field(
                struct_name,
                field_name.clone(),
                decl.fields
                    .iter()
                    .find(|field| field.name == field_name)
                    .map(|field| field.definition_span)
                    .or(Some(decl.source_name.span)),
            ),
            LayoutError::OpaqueField {
                opaque_name,
                field_name,
            } => Diagnostic::opaque_operation(
                opaque_name,
                "use as a by-value aggregate field",
                decl.fields
                    .iter()
                    .find(|field| field.name == field_name)
                    .map(|field| field.definition_span)
                    .or(Some(decl.source_name.span)),
            ),
            LayoutError::EmptyUnion { union_name, span } => Diagnostic::invalid_union(
                union_name,
                "a union requires at least one member",
                Some(span),
            ),
            LayoutError::UnsupportedUnionMember {
                union_name,
                field_name,
                member_type,
                span,
            } => Diagnostic::invalid_union(
                union_name,
                format!(
                    "member `{field_name}` has unsupported type `{member_type}`; union members must be scalar booleans, integers, floats, or flags"
                ),
                Some(span),
            ),
        })
    }
}

/// Reports the first field of `decl` whose type names nothing that resolved.
fn unknown_field_type(decl: &StructDecl) -> Option<Diagnostic> {
    decl.fields.iter().find_map(|field| {
        field
            .ty
            .unresolved_name()
            .map(|name| Diagnostic::unknown_type(name, field.definition_span))
    })
}
