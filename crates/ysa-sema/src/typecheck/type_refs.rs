use super::types::format_type_syntax;
use super::{
    ContainerId, DeclHead, DeclTable, StructTable, Type, TypeReference, builtin_module_registry,
    collect_decl_table, syntax,
};

#[derive(Clone, Copy)]
struct ReferenceLookup<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    current_container_id: ContainerId,
}

/// Public collect type references with heads semantic operation.
pub fn collect_type_references_with_heads<'a>(
    module: &syntax::ModuleSyntax,
    struct_table: &StructTable,
    heads: impl IntoIterator<Item = &'a DeclHead>,
) -> Vec<TypeReference> {
    let decl_table = collect_decl_table(heads, builtin_module_registry().next_module_id());
    let mut refs = Vec::new();
    for item in &module.items {
        collect_type_references_from_item(
            item,
            struct_table,
            &decl_table,
            ContainerId(0),
            &mut refs,
        );
    }
    refs
}

pub(crate) fn resolve_type_reference(
    ty: &syntax::TypeSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    match ty {
        syntax::TypeSyntax::Call {
            callee,
            callee_span,
            args,
            span,
            ..
        } => resolve_type_call_reference(
            ty,
            callee,
            *callee_span,
            args,
            *span,
            ReferenceLookup {
                struct_table,
                decl_table,
                current_container_id,
            },
        ),
        syntax::TypeSyntax::BuiltinCall { args, .. } => args.iter().find_map(|arg| {
            resolve_type_reference_in_expr(arg, struct_table, decl_table, current_container_id)
        }),
        syntax::TypeSyntax::Path { segments, span } => {
            let last = segments.last()?;
            decl_table
                .resolve_in_scope(current_container_id, &last.name)
                .and_then(|decl| {
                    struct_table.get_aggregate(match &decl.ty {
                        Type::Aggregate(aggregate) => aggregate,
                        _ => return None,
                    })
                })
                .map(|info| TypeReference {
                    span: *span,
                    name: format_type_syntax(ty),
                    definition_span: info.definition_span,
                })
        }
        syntax::TypeSyntax::Named { name, span }
            if !matches!(
                name.as_str(),
                "type"
                    | "Allocator"
                    | "Abi"
                    | "Target"
                    | "TargetKind"
                    | "TargetArch"
                    | "TargetOs"
                    | "Link"
                    | "LinkSet"
                    | "bool"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "f32"
                    | "f64"
                    | "string"
            ) =>
        {
            resolve_named_type_reference(
                name,
                *span,
                struct_table,
                decl_table,
                current_container_id,
            )
        }
        syntax::TypeSyntax::Slice { element, .. }
        | syntax::TypeSyntax::UnknownArray { element, .. }
        | syntax::TypeSyntax::FixedArray { element, .. }
        | syntax::TypeSyntax::Option { inner: element, .. }
        | syntax::TypeSyntax::Pointer {
            pointee: element, ..
        } => resolve_type_reference(element, struct_table, decl_table, current_container_id),
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => params
            .iter()
            .find_map(|param| {
                resolve_type_reference(&param.ty, struct_table, decl_table, current_container_id)
            })
            .or_else(|| {
                return_type.as_ref().and_then(|ty| {
                    resolve_type_reference(ty, struct_table, decl_table, current_container_id)
                })
            }),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
            resolve_type_reference(error, struct_table, decl_table, current_container_id).or_else(
                || resolve_type_reference(payload, struct_table, decl_table, current_container_id),
            )
        }
        _ => None,
    }
}

fn resolve_type_call_reference(
    ty: &syntax::TypeSyntax,
    callee: &[syntax::NameExprSyntax],
    callee_span: ysa_diagnostics::Span,
    args: &[syntax::ExprSyntax],
    span: ysa_diagnostics::Span,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    if let Some(info) = lookup.struct_table.get(&format_type_syntax(ty)) {
        return Some(TypeReference {
            span,
            name: format_type_syntax(ty),
            definition_span: info.definition_span,
        });
    }
    let callee_ty = if callee.len() == 1 {
        syntax::TypeSyntax::Named {
            name: callee[0].name.clone(),
            span: callee_span,
        }
    } else {
        syntax::TypeSyntax::Path {
            segments: callee.to_vec(),
            span: callee_span,
        }
    };
    resolve_type_reference(
        &callee_ty,
        lookup.struct_table,
        lookup.decl_table,
        lookup.current_container_id,
    )
    .or_else(|| {
        args.iter().find_map(|arg| {
            resolve_type_reference_in_expr(
                arg,
                lookup.struct_table,
                lookup.decl_table,
                lookup.current_container_id,
            )
        })
    })
}

fn resolve_named_type_reference(
    name: &str,
    span: ysa_diagnostics::Span,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    decl_table
        .resolve_in_scope(current_container_id, name)
        .and_then(|decl| match &decl.ty {
            Type::Aggregate(aggregate) => struct_table.get_aggregate(aggregate),
            _ => None,
        })
        .map(|info| TypeReference {
            span,
            name: name.to_string(),
            definition_span: info.definition_span,
        })
}

pub(crate) fn resolve_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    match expr {
        syntax::ExprSyntax::StructType(members, _) => {
            resolve_struct_type_reference(members, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::StructValue(ty, fields, _) => resolve_struct_value_reference(
            ty,
            fields,
            struct_table,
            decl_table,
            current_container_id,
        ),
        syntax::ExprSyntax::FlagsValue(ty, _, _) | syntax::ExprSyntax::Type(ty) => {
            resolve_type_reference(ty, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::ArrayValue(values, _) => values.iter().find_map(|value| {
            resolve_type_reference_in_expr(value, struct_table, decl_table, current_container_id)
        }),
        syntax::ExprSyntax::Call(callee, args, _) => {
            resolve_call_reference(callee, args, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::TagValue(callee, value, _) => {
            resolve_type_reference_in_expr(callee, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    value.as_ref().and_then(|value| {
                        resolve_type_reference_in_expr(
                            value,
                            struct_table,
                            decl_table,
                            current_container_id,
                        )
                    })
                })
        }
        syntax::ExprSyntax::OrElse(inner, fallback, _)
        | syntax::ExprSyntax::Index(inner, fallback, _)
        | syntax::ExprSyntax::Binary(inner, _, fallback, _) => resolve_pair_reference(
            inner,
            fallback,
            struct_table,
            decl_table,
            current_container_id,
        ),
        syntax::ExprSyntax::Catch { expr, block, .. } => {
            resolve_catch_reference(expr, block, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Field(inner, _)
        | syntax::ExprSyntax::Try(inner, _)
        | syntax::ExprSyntax::Neg(inner, _)
        | syntax::ExprSyntax::Not(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => resolve_slice_range_reference(
            base,
            start,
            end.as_deref(),
            struct_table,
            decl_table,
            current_container_id,
        ),
        syntax::ExprSyntax::Name(name) if !is_builtin_type_name(&name.name) => {
            resolve_named_type_reference(
                &name.name,
                name.span,
                struct_table,
                decl_table,
                current_container_id,
            )
        }
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::Name(_)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_) => None,
    }
}

fn resolve_struct_type_reference(
    members: &[syntax::StructMemberSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    members.iter().find_map(|member| match member {
        syntax::StructMemberSyntax::Field(field) => {
            resolve_type_reference(&field.ty, struct_table, decl_table, current_container_id)
        }
        syntax::StructMemberSyntax::Item(_) => None,
    })
}

fn resolve_struct_value_reference(
    ty: &syntax::TypeSyntax,
    fields: &[syntax::StructValueFieldSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    resolve_type_reference(ty, struct_table, decl_table, current_container_id).or_else(|| {
        fields.iter().find_map(|field| {
            resolve_type_reference_in_expr(
                &field.value,
                struct_table,
                decl_table,
                current_container_id,
            )
        })
    })
}

fn resolve_call_reference(
    callee: &syntax::ExprSyntax,
    args: &[syntax::ExprSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    resolve_type_reference_in_expr(callee, struct_table, decl_table, current_container_id).or_else(
        || {
            args.iter().find_map(|arg| {
                resolve_type_reference_in_expr(arg, struct_table, decl_table, current_container_id)
            })
        },
    )
}

fn is_builtin_type_name(name: &str) -> bool {
    matches!(
        name,
        "type"
            | "bool"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "f32"
            | "f64"
            | "string"
    )
}

fn resolve_pair_reference(
    first: &syntax::ExprSyntax,
    second: &syntax::ExprSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    resolve_type_reference_in_expr(first, struct_table, decl_table, current_container_id).or_else(
        || resolve_type_reference_in_expr(second, struct_table, decl_table, current_container_id),
    )
}

fn resolve_catch_reference(
    expr: &syntax::ExprSyntax,
    block: &syntax::BlockSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    resolve_type_reference_in_expr(expr, struct_table, decl_table, current_container_id).or_else(
        || {
            let mut refs = Vec::new();
            collect_block_type_references(
                block,
                struct_table,
                decl_table,
                current_container_id,
                &mut refs,
            );
            refs.into_iter().next()
        },
    )
}

fn resolve_slice_range_reference(
    base: &syntax::ExprSyntax,
    start: &syntax::ExprSyntax,
    end: Option<&syntax::ExprSyntax>,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    resolve_pair_reference(base, start, struct_table, decl_table, current_container_id).or_else(
        || {
            end.and_then(|end| {
                resolve_type_reference_in_expr(end, struct_table, decl_table, current_container_id)
            })
        },
    )
}

fn collect_type_references_from_item(
    item: &syntax::ItemSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    match item {
        syntax::ItemSyntax::Public { item, .. } => collect_type_references_from_item(
            item,
            struct_table,
            decl_table,
            current_container_id,
            refs,
        ),
        syntax::ItemSyntax::Test(_)
        | syntax::ItemSyntax::Error(_)
        | syntax::ItemSyntax::Opaque(_)
        | syntax::ItemSyntax::Union(_) => {}
        syntax::ItemSyntax::Directive(item) => {
            collect_type_reference_in_expr(
                &item.expr,
                struct_table,
                decl_table,
                current_container_id,
                refs,
            );
        }
        syntax::ItemSyntax::Struct(item) => {
            let nested_container_id = decl_table
                .resolve_member(current_container_id, &item.name)
                .map_or(current_container_id, |decl| decl.container_id);
            collect_type_references_from_struct_members(
                &item.members,
                struct_table,
                decl_table,
                nested_container_id,
                refs,
            );
        }
        syntax::ItemSyntax::Tag(item) => {
            collect_type_references_from_fields(
                &item.variants,
                struct_table,
                decl_table,
                current_container_id,
                refs,
            );
        }
        syntax::ItemSyntax::Flags(item) => {
            if let Some(reference) = resolve_type_reference(
                &item.backing,
                struct_table,
                decl_table,
                current_container_id,
            ) {
                refs.push(reference);
            }
        }
        syntax::ItemSyntax::Protocol(item) => {
            let nested_container_id = decl_table
                .resolve_member(current_container_id, &item.name)
                .map_or(current_container_id, |decl| decl.container_id);
            for method in &item.methods {
                collect_type_references_from_proc_signature(
                    method,
                    struct_table,
                    decl_table,
                    nested_container_id,
                    refs,
                );
            }
        }
        syntax::ItemSyntax::Const(item) => {
            collect_type_reference_in_expr(
                &item.value,
                struct_table,
                decl_table,
                current_container_id,
                refs,
            );
        }
        syntax::ItemSyntax::Proc(item) => {
            collect_type_references_from_proc_signature(
                item,
                struct_table,
                decl_table,
                current_container_id,
                refs,
            );
            collect_block_type_references(
                &item.body,
                struct_table,
                decl_table,
                current_container_id,
                refs,
            );
        }
    }
}

fn collect_type_references_from_struct_members(
    members: &[syntax::StructMemberSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for member in members {
        match member {
            syntax::StructMemberSyntax::Field(field) => {
                if let Some(reference) = resolve_type_reference(
                    &field.ty,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::StructMemberSyntax::Item(item) => {
                collect_type_references_from_item(
                    item,
                    struct_table,
                    decl_table,
                    current_container_id,
                    refs,
                );
            }
        }
    }
}

fn collect_type_references_from_fields(
    fields: &[syntax::FieldSyntax],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for field in fields {
        if let Some(reference) =
            resolve_type_reference(&field.ty, struct_table, decl_table, current_container_id)
        {
            refs.push(reference);
        }
    }
}

fn collect_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    if let Some(reference) =
        resolve_type_reference_in_expr(expr, struct_table, decl_table, current_container_id)
    {
        refs.push(reference);
    }
}

fn collect_type_references_from_proc_signature(
    item: &syntax::ProcSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for param in &item.params {
        if let Some(reference) =
            resolve_type_reference(&param.ty, struct_table, decl_table, current_container_id)
        {
            refs.push(reference);
        }
    }
    if let Some(return_type) = &item.return_type
        && let Some(reference) =
            resolve_type_reference(return_type, struct_table, decl_table, current_container_id)
    {
        refs.push(reference);
    }
}

pub(crate) fn collect_block_type_references(
    block: &syntax::BlockSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    let mut collector = BlockTypeReferenceCollector {
        struct_table,
        decl_table,
        current_container_id,
        refs,
    };
    crate::syntax_visit::walk_block(&mut collector, block);
}

struct BlockTypeReferenceCollector<'a, 'refs> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    current_container_id: ContainerId,
    refs: &'refs mut Vec<TypeReference>,
}

impl<'syntax> crate::syntax_visit::SyntaxVisitor<'syntax> for BlockTypeReferenceCollector<'_, '_> {
    fn visit_stmt(&mut self, statement: &'syntax syntax::StmtSyntax) {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                if let Some(ty) = &binding.ty
                    && let Some(reference) = resolve_type_reference(
                        ty,
                        self.struct_table,
                        self.decl_table,
                        self.current_container_id,
                    )
                {
                    self.refs.push(reference);
                }
            }
            syntax::StmtSyntax::Match(match_stmt) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &match_stmt.value,
                    self.struct_table,
                    self.decl_table,
                    self.current_container_id,
                ) {
                    self.refs.push(reference);
                }
                for arm in &match_stmt.arms {
                    crate::syntax_visit::walk_block(self, &arm.block);
                }
            }
            syntax::StmtSyntax::Give(expr) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    expr,
                    self.struct_table,
                    self.decl_table,
                    self.current_container_id,
                ) {
                    self.refs.push(reference);
                }
            }
            syntax::StmtSyntax::For(for_stmt) => {
                match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => {
                        if let Some(reference) = resolve_type_reference_in_expr(
                            expr,
                            self.struct_table,
                            self.decl_table,
                            self.current_container_id,
                        ) {
                            self.refs.push(reference);
                        }
                    }
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        if let Some(reference) = resolve_type_reference_in_expr(
                            start,
                            self.struct_table,
                            self.decl_table,
                            self.current_container_id,
                        ) {
                            self.refs.push(reference);
                        }
                        if let Some(reference) = resolve_type_reference_in_expr(
                            end,
                            self.struct_table,
                            self.decl_table,
                            self.current_container_id,
                        ) {
                            self.refs.push(reference);
                        }
                    }
                }
                crate::syntax_visit::walk_block(self, &for_stmt.body);
            }
            _ => {}
        }
    }
}
