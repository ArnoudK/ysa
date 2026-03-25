use std::collections::HashMap;

use ysa_diagnostics::Diagnostic;
use ysa_syntax as syntax;

use crate::*;

pub fn collect_struct_table(module: &syntax::ModuleSyntax) -> StructTable {
    let heads = collect_decl_heads(module, &ModuleKey::SourcePath("<memory>".to_string()));
    collect_struct_table_from_heads(heads.iter())
}

pub fn collect_struct_table_from_heads<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> StructTable {
    let struct_decls = heads
        .into_iter()
        .filter_map(|head| match head {
            DeclHead::Struct(item) => Some((item.name.clone(), item.clone())),
            DeclHead::Proc(_) => None,
        })
        .collect::<HashMap<_, _>>();
    let mut layouts = HashMap::new();
    let mut visiting = Vec::new();

    struct_decls
        .iter()
        .map(|(name, item)| {
            let layout = compute_struct_layout(
                name,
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
            (
                name.clone(),
                StructInfo {
                    decl_id: item.decl_id,
                    container_id: item.container_id,
                    definition_span: item.definition_span,
                    fields: item
                        .fields
                        .iter()
                        .map(|field| (field.name.clone(), field.ty.clone()))
                        .collect(),
                    layout,
                },
            )
        })
        .collect()
}

pub fn validate_struct_layouts_from_heads<'a>(
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> Vec<Diagnostic> {
    let struct_decls = heads
        .into_iter()
        .filter_map(|head| match head {
            DeclHead::Struct(item) => Some((item.name.clone(), item.clone())),
            DeclHead::Proc(_) => None,
        })
        .collect::<HashMap<_, _>>();
    let mut layouts = HashMap::new();
    let mut visiting = Vec::new();
    let mut diagnostics = Vec::new();

    for (name, decl) in &struct_decls {
        if let Err(error) = compute_struct_layout(
            name,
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

pub fn elaborated_heads(module: &ElaboratedModule) -> Vec<DeclHead> {
    let mut heads = module.source_heads.clone();
    heads.extend(module.generated_decls.iter().map(|decl| decl.head.clone()));
    heads
}

pub(crate) fn elaborated_head_refs(module: &ElaboratedModule) -> Vec<&DeclHead> {
    let mut heads = Vec::with_capacity(module.source_heads.len() + module.generated_decls.len());
    heads.extend(module.source_heads.iter());
    heads.extend(module.generated_decls.iter().map(|decl| &decl.head));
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
        Type::Type | Type::Module(_) | Type::ConstInt | Type::Unit | Type::Unknown => None,
        Type::Bool | Type::I8 | Type::U8 => Some(TypeLayout { size: 1, align: 1 }),
        Type::I16 | Type::U16 => Some(TypeLayout { size: 2, align: 2 }),
        Type::I32 | Type::U32 | Type::F32 => Some(TypeLayout { size: 4, align: 4 }),
        Type::I64 | Type::U64 | Type::F64 => Some(TypeLayout { size: 8, align: 8 }),
        Type::Isize | Type::Usize => Some(TypeLayout {
            size: target.isize_size,
            align: target.isize_align,
        }),
        Type::Pointer { .. } => Some(TypeLayout {
            size: target.pointer_size,
            align: target.pointer_align,
        }),
        Type::Slice(_) | Type::String => Some(TypeLayout {
            size: 16,
            align: target.pointer_align.max(8),
        }),
        Type::Struct(name) => structs.get(name).map(|item| TypeLayout {
            size: item.layout.size,
            align: item.layout.align,
        }),
    }
}

fn compute_struct_layout(
    name: &str,
    decls: &HashMap<String, StructDecl>,
    layouts: &mut HashMap<String, StructLayout>,
    visiting: &mut Vec<String>,
    target: TargetLayout,
) -> Result<StructLayout, LayoutError> {
    if let Some(layout) = layouts.get(name) {
        return Ok(layout.clone());
    }
    if visiting.iter().any(|item| item == name) {
        return Err(LayoutError::Recursive {
            struct_name: name.to_string(),
        });
    }
    let Some(decl) = decls.get(name) else {
        return Err(LayoutError::MissingDecl {
            struct_name: name.to_string(),
        });
    };
    visiting.push(name.to_string());

    let mut offset = 0u64;
    let mut max_align = 1u64;
    let mut field_layouts = Vec::with_capacity(decl.fields.len());

    for field in &decl.fields {
        let field_layout =
            compute_type_layout_from_decls(&field.ty, decls, layouts, visiting, target)?
                .ok_or_else(|| LayoutError::UnsupportedField {
                    struct_name: name.to_string(),
                    field_name: field.name.clone(),
                })?;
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
    layouts.insert(name.to_string(), layout.clone());
    Ok(layout)
}

fn compute_type_layout_from_decls(
    ty: &Type,
    decls: &HashMap<String, StructDecl>,
    layouts: &mut HashMap<String, StructLayout>,
    visiting: &mut Vec<String>,
    target: TargetLayout,
) -> Result<Option<TypeLayout>, LayoutError> {
    match ty {
        Type::Struct(name) => {
            let layout = compute_struct_layout(name, decls, layouts, visiting, target)?;
            Ok(Some(TypeLayout {
                size: layout.size,
                align: layout.align,
            }))
        }
        other => Ok(layout_of_type(other, &HashMap::new(), target)),
    }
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
