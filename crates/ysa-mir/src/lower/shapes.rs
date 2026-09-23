use super::{
    AggregateKind, AggregateType, Arc, MirAggregateKind, MirStruct, MirStructTable,
    StructLoweringInfo, StructLoweringTable, Type,
};

pub(super) fn current_field_type(
    ty: &Type,
    field: &str,
    struct_info: &StructLoweringTable,
) -> Result<Type, String> {
    match ty {
        Type::Aggregate(aggregate) => aggregate_info_by_type(aggregate, struct_info)
            .and_then(|info| {
                info.field_indices
                    .get(field)
                    .and_then(|index| info.field_types.get(*index as usize))
            })
            .cloned()
            .ok_or_else(|| format!("field `{field}` has no lowered type on `{}`", ty.display())),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => match field {
            "len" => Ok(Type::U64),
            "ptr" => Ok(Type::UnknownArray {
                element: Arc::clone(element),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            }),
            _ => Err(format!(
                "field `{field}` has no lowered type on `{}`",
                ty.display()
            )),
        },
        Type::String => match field {
            "len" => Ok(Type::U64),
            "ptr" => Ok(Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            }),
            _ => Err(format!(
                "field `{field}` has no lowered type on `{}`",
                ty.display()
            )),
        },
        _ => Err(format!(
            "field `{field}` has no lowered type on `{}`",
            ty.display()
        )),
    }
}

pub(super) fn aggregate_info_by_type<'a>(
    aggregate: &AggregateType,
    struct_info: &'a StructLoweringTable,
) -> Option<&'a StructLoweringInfo> {
    struct_info.get(aggregate)
}

pub(super) fn field_projection_index(
    ty: &Type,
    field: &str,
    struct_info: &StructLoweringTable,
) -> Result<u32, String> {
    match ty {
        Type::Aggregate(aggregate) => aggregate_info_by_type(aggregate, struct_info)
            .and_then(|info| info.field_indices.get(field))
            .copied()
            .ok_or_else(|| {
                format!(
                    "field `{field}` has no lowered projection index on `{}`",
                    ty.display()
                )
            }),
        Type::Slice { .. } | Type::String => match field {
            "len" => Ok(0),
            "ptr" => Ok(1),
            _ => Err(format!(
                "field `{field}` has no lowered projection index on `{}`",
                ty.display()
            )),
        },
        _ => Err(format!(
            "field `{field}` has no lowered projection index on `{}`",
            ty.display()
        )),
    }
}

pub(super) fn build_struct_shapes(struct_info: StructLoweringTable) -> MirStructTable {
    struct_info
        .into_entries()
        .into_iter()
        .map(|(decl_id, info)| {
            let (field_names, field_types, kind) = match info.kind {
                AggregateKind::Struct => {
                    (info.field_names, info.field_types, MirAggregateKind::Struct)
                }
                AggregateKind::Tag => {
                    let mut field_names = vec!["$tag".to_string()];
                    let variant_count = info.field_names.len();
                    field_names.extend(info.field_names);
                    let mut field_types = Vec::with_capacity(info.field_types.len() + 1);
                    field_types.push(tag_discriminant_type(variant_count));
                    field_types.extend(info.field_types);
                    (field_names, field_types, MirAggregateKind::Tag)
                }
                AggregateKind::Flags(repr) => (
                    vec!["$bits".to_string()],
                    vec![repr.storage_type()],
                    MirAggregateKind::Flags,
                ),
                AggregateKind::Union => (
                    info.field_names.clone(),
                    info.field_types.clone(),
                    MirAggregateKind::Union,
                ),
                AggregateKind::Opaque => (Vec::new(), Vec::new(), MirAggregateKind::Opaque),
            };
            (
                decl_id,
                MirStruct {
                    name: info.name,
                    kind,
                    field_names,
                    field_types,
                },
            )
        })
        .collect()
}

pub(super) fn tag_discriminant_type(variant_count: usize) -> Type {
    if u8::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U8
    } else if u16::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U16
    } else if u32::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U32
    } else {
        Type::U64
    }
}

pub(super) fn struct_field_order<'a>(
    struct_info: &'a StructLoweringTable,
    aggregate: &AggregateType,
) -> Result<&'a [String], String> {
    let Some(fields) = aggregate_info_by_type(aggregate, struct_info) else {
        return Err(format!(
            "aggregate `{}` has no lowered struct shape",
            aggregate.name
        ));
    };
    Ok(&fields.field_names)
}

pub(super) fn tag_variant_index_from_type(
    ty: &Type,
    variant_name: &str,
    struct_info: &StructLoweringTable,
) -> Result<u32, String> {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => Ok(0),
            "ok" => Ok(1),
            _ => Err(format!(
                "variant `{variant_name}` is not defined on `{}`",
                ty.display()
            )),
        };
    }
    let Type::Aggregate(aggregate) = ty else {
        return Err(format!(
            "variant `{variant_name}` lookup requires a tag, found `{}`",
            ty.display()
        ));
    };
    aggregate_info_by_type(aggregate, struct_info)
        .and_then(|info| info.field_indices.get(variant_name))
        .copied()
        .ok_or_else(|| {
            format!(
                "variant `{variant_name}` is not defined on `{}`",
                ty.display()
            )
        })
}

pub(super) fn tag_variant_payload_index(
    ty: &Type,
    variant_name: &str,
    struct_info: &StructLoweringTable,
) -> Result<u32, String> {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => Ok(1),
            "ok" => Ok(2),
            _ => Err(format!(
                "variant `{variant_name}` is not defined on `{}`",
                ty.display()
            )),
        };
    }
    tag_variant_index_from_type(ty, variant_name, struct_info)?
        .checked_add(1)
        .ok_or_else(|| format!("variant payload index overflow for `{}`", ty.display()))
}
