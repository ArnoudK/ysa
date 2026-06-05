use super::types::format_type_syntax;
use super::*;

pub(crate) fn resolve_type_reference(
    ty: &syntax::TypeSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    match ty {
        syntax::TypeSyntax::Builtin { .. } => None,
        syntax::TypeSyntax::Call {
            callee,
            callee_span,
            args,
            span,
            ..
        } => {
            if let Some(info) = struct_table.get(&format_type_syntax(ty)) {
                return Some(TypeReference {
                    span: *span,
                    name: format_type_syntax(ty),
                    definition_span: info.definition_span,
                });
            }
            let callee_ty = if callee.len() == 1 {
                syntax::TypeSyntax::Named {
                    name: callee[0].name.clone(),
                    span: *callee_span,
                }
            } else {
                syntax::TypeSyntax::Path {
                    segments: callee.clone(),
                    span: *callee_span,
                }
            };
            if let Some(reference) =
                resolve_type_reference(&callee_ty, struct_table, decl_table, current_container_id)
            {
                return Some(reference);
            }
            for arg in args {
                if let Some(reference) = resolve_type_reference_in_expr(
                    arg,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::TypeSyntax::BuiltinCall { args, .. } => args.iter().find_map(|arg| {
            resolve_type_reference_in_expr(arg, struct_table, decl_table, current_container_id)
        }),
        syntax::TypeSyntax::Path { segments, span } => {
            let Some(last) = segments.last() else {
                return None;
            };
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
            decl_table
                .resolve_in_scope(current_container_id, name)
                .and_then(|decl| {
                    struct_table.get_aggregate(match &decl.ty {
                        Type::Aggregate(aggregate) => aggregate,
                        _ => return None,
                    })
                })
                .map(|info| TypeReference {
                    span: *span,
                    name: name.clone(),
                    definition_span: info.definition_span,
                })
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

pub(crate) fn resolve_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
) -> Option<TypeReference> {
    match expr {
        syntax::ExprSyntax::StructType(members, _) => {
            for member in members {
                if let syntax::StructMemberSyntax::Field(field) = member
                    && let Some(reference) = resolve_type_reference(
                        &field.ty,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::StructValue(ty, fields, _) => {
            if let Some(reference) =
                resolve_type_reference(ty, struct_table, decl_table, current_container_id)
            {
                return Some(reference);
            }
            for field in fields {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &field.value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::ArrayValue(values, _) => {
            for value in values {
                if let Some(reference) = resolve_type_reference_in_expr(
                    value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::Type(ty) => {
            resolve_type_reference(ty, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Call(callee, args) => {
            if let Some(reference) = resolve_type_reference_in_expr(
                callee,
                struct_table,
                decl_table,
                current_container_id,
            ) {
                return Some(reference);
            }
            for arg in args {
                if let Some(reference) = resolve_type_reference_in_expr(
                    arg,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    return Some(reference);
                }
            }
            None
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
        syntax::ExprSyntax::Try(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::OrElse(inner, fallback, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    resolve_type_reference_in_expr(
                        fallback,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
        }
        syntax::ExprSyntax::Catch { expr, block, .. } => {
            resolve_type_reference_in_expr(expr, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    let mut refs = Vec::new();
                    collect_block_type_references(
                        block,
                        struct_table,
                        decl_table,
                        current_container_id,
                        &mut refs,
                    );
                    refs.into_iter().next()
                })
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Field(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Index(inner, index, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    resolve_type_reference_in_expr(
                        index,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
        }
        syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => resolve_type_reference_in_expr(base, struct_table, decl_table, current_container_id)
            .or_else(|| {
                resolve_type_reference_in_expr(
                    start,
                    struct_table,
                    decl_table,
                    current_container_id,
                )
            })
            .or_else(|| {
                end.as_ref().and_then(|end| {
                    resolve_type_reference_in_expr(
                        end,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
            }),
        syntax::ExprSyntax::Neg(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Not(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table, decl_table, current_container_id)
        }
        syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
            resolve_type_reference_in_expr(lhs, struct_table, decl_table, current_container_id)
                .or_else(|| {
                    resolve_type_reference_in_expr(
                        rhs,
                        struct_table,
                        decl_table,
                        current_container_id,
                    )
                })
        }
        syntax::ExprSyntax::Name(name)
            if !matches!(
                name.name.as_str(),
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
            ) =>
        {
            decl_table
                .resolve_in_scope(current_container_id, &name.name)
                .and_then(|decl| {
                    struct_table.get_aggregate(match &decl.ty {
                        Type::Aggregate(aggregate) => aggregate,
                        _ => return None,
                    })
                })
                .map(|info| TypeReference {
                    span: name.span,
                    name: name.name.clone(),
                    definition_span: info.definition_span,
                })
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

pub(crate) fn collect_block_type_references(
    block: &syntax::BlockSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    current_container_id: ContainerId,
    refs: &mut Vec<TypeReference>,
) {
    for statement in &block.statements {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                if let Some(ty) = &binding.ty
                    && let Some(reference) =
                        resolve_type_reference(ty, struct_table, decl_table, current_container_id)
                {
                    refs.push(reference);
                }
            }
            syntax::StmtSyntax::Match(match_stmt) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    &match_stmt.value,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
                for arm in &match_stmt.arms {
                    collect_block_type_references(
                        &arm.block,
                        struct_table,
                        decl_table,
                        current_container_id,
                        refs,
                    );
                }
            }
            syntax::StmtSyntax::Give(expr) => {
                if let Some(reference) = resolve_type_reference_in_expr(
                    expr,
                    struct_table,
                    decl_table,
                    current_container_id,
                ) {
                    refs.push(reference);
                }
            }
            syntax::StmtSyntax::For(for_stmt) => {
                match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => {
                        if let Some(reference) = resolve_type_reference_in_expr(
                            expr,
                            struct_table,
                            decl_table,
                            current_container_id,
                        ) {
                            refs.push(reference);
                        }
                    }
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        if let Some(reference) = resolve_type_reference_in_expr(
                            start,
                            struct_table,
                            decl_table,
                            current_container_id,
                        ) {
                            refs.push(reference);
                        }
                        if let Some(reference) = resolve_type_reference_in_expr(
                            end,
                            struct_table,
                            decl_table,
                            current_container_id,
                        ) {
                            refs.push(reference);
                        }
                    }
                }
                collect_block_type_references(
                    &for_stmt.body,
                    struct_table,
                    decl_table,
                    current_container_id,
                    refs,
                );
            }
            _ => {}
        }
    }
}
