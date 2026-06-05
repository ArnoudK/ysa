use std::collections::HashMap;

use ysa_diagnostics::Diagnostic;
use ysa_syntax as syntax;

use crate::*;

pub fn collect_struct_table(module: &syntax::ModuleSyntax) -> StructTable {
    let heads = collect_decl_heads(
        module,
        &ModuleKey::SourcePath("<memory>".to_string().into()),
    );
    collect_struct_table_from_heads(heads.iter())
}

pub fn collect_struct_table_from_heads<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> StructTable {
    let struct_decls = collect_struct_decls(heads);
    let mut layouts = HashMap::new();
    let mut visiting = Vec::new();

    let mut table = StructTable::default();
    for (key, item) in &struct_decls {
        let layout = compute_struct_layout(
            key,
            &struct_decls,
            &mut layouts,
            &mut visiting,
            default_target_layout(),
        )
        .unwrap_or_else(|_| StructLayout {
            size: 0,
            align: 1,
            fields: Vec::new(),
        });
        table.insert(StructInfo {
            name: item.name.clone(),
            decl_id: item.decl_id,
            container_id: item.container_id,
            canonical_path: item.canonical_path.clone(),
            definition_span: item.definition_span,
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

pub fn validate_struct_layouts_from_heads<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> Vec<Diagnostic> {
    let struct_decls = collect_struct_decls(heads);
    let mut layouts = HashMap::new();
    let mut visiting = Vec::new();
    let mut diagnostics = Vec::new();

    for (key, decl) in &struct_decls {
        if let Err(error) = compute_struct_layout(
            key,
            &struct_decls,
            &mut layouts,
            &mut visiting,
            default_target_layout(),
        ) {
            diagnostics.push(error.into_diagnostic(decl));
        }
    }

    diagnostics
}

fn collect_struct_decls<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> HashMap<(ModuleKey, DeclId), StructDecl> {
    heads
        .into_iter()
        .filter_map(|head| match head {
            DeclHead::Struct(item) => Some((
                (item.canonical_path.module.clone(), item.decl_id),
                item.clone(),
            )),
            DeclHead::Protocol(_) | DeclHead::Const(_) | DeclHead::Proc(_) => None,
        })
        .collect()
}

pub fn elaborated_heads(module: &ElaboratedModule) -> Vec<DeclHead> {
    let mut heads = module.source_heads.clone();
    heads.extend(module.generated_decls.iter().map(|decl| decl.head.clone()));
    normalize_decl_heads(&mut heads);
    heads
}

pub fn default_target_layout() -> TargetLayout {
    TargetLayout {
        pointer_size: 8,
        pointer_align: 8,
        isize_size: 8,
        isize_align: 8,
    }
}

pub fn layout_of_type(
    ty: &Type,
    structs: &StructTable,
    target: TargetLayout,
) -> Option<TypeLayout> {
    match ty {
        Type::Type
        | Type::Abi
        | Type::Target
        | Type::TargetKind
        | Type::TargetArch
        | Type::TargetOs
        | Type::Link
        | Type::LinkSet
        | Type::Module(_)
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Unknown => None,
        Type::Bool | Type::I8 | Type::U8 => Some(TypeLayout { size: 1, align: 1 }),
        Type::I16 | Type::U16 => Some(TypeLayout { size: 2, align: 2 }),
        Type::I32 | Type::U32 | Type::F32 => Some(TypeLayout { size: 4, align: 4 }),
        Type::I64 | Type::U64 | Type::F64 => Some(TypeLayout { size: 8, align: 8 }),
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
        Type::Pointer { .. } => Some(TypeLayout {
            size: target.pointer_size,
            align: target.pointer_align,
        }),
        Type::Proc { .. } => Some(TypeLayout {
            size: target.pointer_size,
            align: target.pointer_align,
        }),
        Type::UnknownArray { .. } => Some(TypeLayout {
            size: target.pointer_size,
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
        Type::Allocator | Type::Gc => Some(TypeLayout {
            size: 16,
            align: target.pointer_align.max(8),
        }),
        Type::Aggregate(aggregate) => structs.get_aggregate(aggregate).map(|item| TypeLayout {
            size: item.layout.size,
            align: item.layout.align,
        }),
    }
}

fn compute_struct_layout(
    key: &(ModuleKey, DeclId),
    decls: &HashMap<(ModuleKey, DeclId), StructDecl>,
    layouts: &mut HashMap<(ModuleKey, DeclId), StructLayout>,
    visiting: &mut Vec<(ModuleKey, DeclId)>,
    target: TargetLayout,
) -> Result<StructLayout, LayoutError> {
    if let Some(layout) = layouts.get(key) {
        return Ok(layout.clone());
    }
    if visiting.contains(key) {
        let struct_name = decls
            .get(key)
            .map(|decl| decl.name.clone())
            .unwrap_or_else(|| display_layout_key(key));
        return Err(LayoutError::Recursive { struct_name });
    }
    let Some(decl) = decls.get(key) else {
        return Err(LayoutError::MissingDecl {
            struct_name: display_layout_key(key),
        });
    };
    visiting.push(key.clone());

    let mut offset = 0u64;
    let mut max_align = 1u64;
    let mut field_layouts = Vec::new();

    if matches!(decl.kind, AggregateKind::Tag) {
        let tag_layout = TypeLayout { size: 1, align: 1 };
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
        let field_layout =
            match compute_type_layout_from_decls(&field.ty, decls, layouts, visiting, target)? {
                Some(field_layout) => field_layout,
                None if matches!(decl.kind, AggregateKind::Tag)
                    && matches!(field.ty, Type::Unit) =>
                {
                    TypeLayout { size: 0, align: 1 }
                }
                None => {
                    return Err(LayoutError::UnsupportedField {
                        struct_name: decl.name.clone(),
                        field_name: field.name.clone(),
                    });
                }
            };
        offset = align_to(offset, field_layout.align);
        field_layouts.push(FieldLayout {
            name: field.name.clone(),
            offset,
            size: field_layout.size,
            align: field_layout.align,
        });
        offset += field_layout.size;
        max_align = max_align.max(field_layout.align);
    }

    let size = align_to(offset, max_align);
    visiting.pop();

    let layout = StructLayout {
        size,
        align: max_align,
        fields: field_layouts,
    };
    layouts.insert(key.clone(), layout.clone());
    Ok(layout)
}

fn compute_type_layout_from_decls(
    ty: &Type,
    decls: &HashMap<(ModuleKey, DeclId), StructDecl>,
    layouts: &mut HashMap<(ModuleKey, DeclId), StructLayout>,
    visiting: &mut Vec<(ModuleKey, DeclId)>,
    target: TargetLayout,
) -> Result<Option<TypeLayout>, LayoutError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let Some(module_key) = aggregate.module_key.clone() else {
                return Err(LayoutError::MissingDecl {
                    struct_name: aggregate.name.to_string(),
                });
            };
            let key = (module_key, aggregate.decl_id);
            let layout = compute_struct_layout(&key, decls, layouts, visiting, target)?;
            Ok(Some(TypeLayout {
                size: layout.size,
                align: layout.align,
            }))
        }
        Type::Option(inner) => {
            let payload = compute_type_layout_from_decls(inner, decls, layouts, visiting, target)?;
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
            let error = compute_type_layout_from_decls(error, decls, layouts, visiting, target)?;
            let payload =
                compute_type_layout_from_decls(payload, decls, layouts, visiting, target)?;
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
        other => Ok(layout_of_type(other, &StructTable::default(), target)),
    }
}

fn display_layout_key(key: &(ModuleKey, DeclId)) -> String {
    format!("{}::<decl:{}>", key.0.display(), key.1.0)
}

fn align_to(value: u64, align: u64) -> u64 {
    if align == 0 {
        return value;
    }
    let mask = align - 1;
    (value + mask) & !mask
}

enum LayoutError {
    Recursive {
        struct_name: String,
    },
    MissingDecl {
        struct_name: String,
    },
    UnsupportedField {
        struct_name: String,
        field_name: String,
    },
}

impl LayoutError {
    fn into_diagnostic(self, decl: &StructDecl) -> Diagnostic {
        match self {
            LayoutError::Recursive { struct_name } => Diagnostic::error(
                format!("recursive struct layout is not supported for `{struct_name}`"),
                Some(decl.definition_span),
            ),
            LayoutError::MissingDecl { struct_name } => Diagnostic::error(
                format!("missing struct declaration for layout `{struct_name}`"),
                Some(decl.definition_span),
            ),
            LayoutError::UnsupportedField {
                struct_name,
                field_name,
            } => Diagnostic::error(
                format!("unsupported C layout for field `{field_name}` in struct `{struct_name}`"),
                decl.fields
                    .iter()
                    .find(|field| field.name == field_name)
                    .map(|field| field.definition_span)
                    .or(Some(decl.definition_span)),
            ),
        }
    }
}
