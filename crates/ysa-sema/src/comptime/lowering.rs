//! Lowers source syntax into the small IR consumed by the comptime VM.

use ysa_syntax as syntax;

use crate::{StructTable, Type, typecheck::analyze_match_pattern, typecheck::syntax_expr_span};

use super::{
    ComptimeExprIr, ComptimeFieldIr, ComptimeMatchArmIr, ComptimeStmtIr, ComptimeStructMemberIr,
    ComptimeTypeIr, Span, display_syntax_path_segments, lower_comptime_callee,
};

pub(super) fn lower_comptime_body(body: &syntax::BlockSyntax) -> Option<Vec<ComptimeStmtIr>> {
    body.statements
        .iter()
        .map(lower_comptime_stmt)
        .collect::<Option<Vec<_>>>()
}

fn lower_comptime_stmt(statement: &syntax::StmtSyntax) -> Option<ComptimeStmtIr> {
    match statement {
        syntax::StmtSyntax::Assign(assignment) => Some(ComptimeStmtIr::Assign {
            root: assignment.target.root.clone(),
            fields: assignment
                .target
                .projections
                .iter()
                .map(|projection| match projection {
                    syntax::PlaceProjectionSyntax::Field(name, _) => Some(name.clone()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?,
            value: lower_comptime_expr(&assignment.value)?,
        }),
        syntax::StmtSyntax::Binding(binding) => Some(ComptimeStmtIr::Bind {
            name: binding.name.clone(),
            value: lower_comptime_expr(&binding.value)?,
        }),
        syntax::StmtSyntax::Expr(expr) | syntax::StmtSyntax::Discard { value: expr, .. } => {
            Some(ComptimeStmtIr::Expr(lower_comptime_expr(expr)?))
        }
        syntax::StmtSyntax::Match(match_stmt) => Some(ComptimeStmtIr::Match {
            span: syntax_expr_span(&match_stmt.value),
            value: lower_comptime_expr(&match_stmt.value)?,
            arms: match_stmt
                .arms
                .iter()
                .map(|arm| {
                    let pattern = analyze_match_pattern(
                        &arm.pattern,
                        &Type::Unknown,
                        &StructTable::default(),
                        &mut Vec::new(),
                    );
                    Some(ComptimeMatchArmIr {
                        pattern,
                        guard: arm.guard.as_ref().and_then(|guard| {
                            Some((lower_comptime_expr(guard)?, syntax_expr_span(guard)))
                        }),
                        block: lower_comptime_body(&arm.block)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        }),
        syntax::StmtSyntax::Return {
            value: Some(expr), ..
        } => Some(ComptimeStmtIr::Return(lower_comptime_expr(expr)?)),
        syntax::StmtSyntax::Return { value: None, .. }
        | syntax::StmtSyntax::Give(_)
        | syntax::StmtSyntax::Asm(_)
        | syntax::StmtSyntax::For(_)
        | syntax::StmtSyntax::While(_)
        | syntax::StmtSyntax::Defer { .. }
        | syntax::StmtSyntax::Break { .. }
        | syntax::StmtSyntax::Continue { .. } => None,
    }
}

pub(super) fn lower_comptime_expr(expr: &syntax::ExprSyntax) -> Option<ComptimeExprIr> {
    match expr {
        syntax::ExprSyntax::Int(value, _) => Some(ComptimeExprIr::Int(*value)),
        syntax::ExprSyntax::Bool(value, _) => Some(ComptimeExprIr::Bool(*value)),
        syntax::ExprSyntax::String(value, _) => Some(ComptimeExprIr::String(value.clone())),
        syntax::ExprSyntax::ArrayValue(values, span) => lower_comptime_array(values, *span),
        syntax::ExprSyntax::StructValue(_, fields, span) => {
            lower_comptime_struct_value(fields, *span)
        }
        syntax::ExprSyntax::Type(ty) => Some(ComptimeExprIr::Type(lower_comptime_type(ty)?)),
        syntax::ExprSyntax::Name(name) if name.name == "None" => {
            Some(ComptimeExprIr::OptionNone(name.span))
        }
        syntax::ExprSyntax::Name(name) => Some(ComptimeExprIr::Name(name.name.clone(), name.span)),
        syntax::ExprSyntax::InferredMember(name) => {
            Some(ComptimeExprIr::Name(format!(".{}", name.name), name.span))
        }
        syntax::ExprSyntax::Field(base, field) => Some(ComptimeExprIr::Field {
            base: Box::new(lower_comptime_expr(base)?),
            field: field.name.clone(),
            field_span: field.span,
            span: syntax_expr_span(expr),
        }),
        syntax::ExprSyntax::StructType(members, span) => Some(ComptimeExprIr::StructType {
            members: members
                .iter()
                .map(|member| match member {
                    syntax::StructMemberSyntax::Field(field) => {
                        Some(ComptimeStructMemberIr::Field(ComptimeFieldIr {
                            name: field.name.clone(),
                            definition_span: field.name_span,
                            mutable: field.mutable,
                            ty: lower_comptime_type(&field.ty)?,
                        }))
                    }
                    syntax::StructMemberSyntax::Item(item) => {
                        Some(ComptimeStructMemberIr::Item(item.clone()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::ExprSyntax::TagValue(base, payload, span) => {
            lower_comptime_tag_value(base, payload.as_deref(), *span)
        }
        syntax::ExprSyntax::Call(callee, args, _) => lower_comptime_call(expr, callee, args),
        syntax::ExprSyntax::Binary(
            lhs,
            op @ (syntax::BinaryOpSyntax::Eq
            | syntax::BinaryOpSyntax::Lt
            | syntax::BinaryOpSyntax::Le
            | syntax::BinaryOpSyntax::Gt
            | syntax::BinaryOpSyntax::Ge),
            rhs,
            span,
        ) => Some(ComptimeExprIr::Compare(
            Box::new(lower_comptime_expr(lhs)?),
            *op,
            Box::new(lower_comptime_expr(rhs)?),
            *span,
        )),
        syntax::ExprSyntax::Neg(expr, _) => {
            Some(ComptimeExprIr::Neg(Box::new(lower_comptime_expr(expr)?)))
        }
        syntax::ExprSyntax::Not(expr, _) => {
            Some(ComptimeExprIr::Not(Box::new(lower_comptime_expr(expr)?)))
        }
        syntax::ExprSyntax::OrElse(value, fallback, span) => Some(ComptimeExprIr::OrElse(
            Box::new(lower_comptime_expr(value)?),
            Box::new(lower_comptime_expr(fallback)?),
            *span,
        )),
        syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::FlagsValue(_, _, _)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::AddressOf(_, _)
        | syntax::ExprSyntax::Deref(_, _)
        | syntax::ExprSyntax::Index(_, _, _)
        | syntax::ExprSyntax::SliceRange { .. }
        | syntax::ExprSyntax::Try(_, _)
        | syntax::ExprSyntax::Catch { .. }
        | syntax::ExprSyntax::Binary(_, _, _, _) => None,
    }
}

fn lower_comptime_array(values: &[syntax::ExprSyntax], span: Span) -> Option<ComptimeExprIr> {
    Some(ComptimeExprIr::Array(
        values
            .iter()
            .map(lower_comptime_expr)
            .collect::<Option<Vec<_>>>()?,
        span,
    ))
}

fn lower_comptime_struct_value(
    fields: &[syntax::StructValueFieldSyntax],
    span: Span,
) -> Option<ComptimeExprIr> {
    Some(ComptimeExprIr::StructValue(
        fields
            .iter()
            .map(|field| Some((field.name.clone(), lower_comptime_expr(&field.value)?)))
            .collect::<Option<Vec<_>>>()?,
        span,
    ))
}

fn lower_comptime_tag_value(
    base: &syntax::ExprSyntax,
    payload: Option<&syntax::ExprSyntax>,
    span: Span,
) -> Option<ComptimeExprIr> {
    let syntax::ExprSyntax::Field(owner, variant) = base else {
        return None;
    };
    Some(ComptimeExprIr::Variant {
        type_name: lower_comptime_callee(owner).map(|segments| segments.join(".")),
        name: variant.name.clone(),
        payload: match payload {
            Some(payload) => Some(Box::new(lower_comptime_expr(payload)?)),
            None => None,
        },
        span,
    })
}

fn lower_comptime_call(
    expr: &syntax::ExprSyntax,
    callee: &syntax::ExprSyntax,
    args: &[syntax::ExprSyntax],
) -> Option<ComptimeExprIr> {
    if matches!(callee, syntax::ExprSyntax::Builtin(builtin) if builtin.kind == syntax::BuiltinKind::Assert)
        && (1..=2).contains(&args.len())
    {
        return Some(ComptimeExprIr::Assert {
            condition: Box::new(lower_comptime_expr(&args[0])?),
            condition_span: syntax_expr_span(&args[0]),
            message: match args.get(1) {
                Some(arg) => Some(Box::new(lower_comptime_expr(arg)?)),
                None => None,
            },
            span: syntax_expr_span(expr),
        });
    }
    let args = args
        .iter()
        .map(lower_comptime_expr)
        .collect::<Option<Vec<_>>>()?;
    let span = syntax_expr_span(expr);
    match callee {
        syntax::ExprSyntax::Name(name) if name.name == "Some" && args.len() == 1 => {
            let value = args.into_iter().next()?;
            Some(ComptimeExprIr::OptionSome(Box::new(value), span))
        }
        syntax::ExprSyntax::Builtin(builtin) => Some(ComptimeExprIr::BuiltinCall {
            builtin: builtin.name.clone(),
            args,
            span,
        }),
        _ => Some(ComptimeExprIr::Call {
            callee: lower_comptime_callee(callee)?,
            args,
            span,
        }),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "type syntax is lowered exhaustively in one place"
)]
pub(super) fn lower_comptime_type(ty: &syntax::TypeSyntax) -> Option<ComptimeTypeIr> {
    match ty {
        syntax::TypeSyntax::Resolved { binding, .. } => Some(ComptimeTypeIr::Resolved(
            crate::Type::Aggregate(binding.as_ref().into()),
        )),
        syntax::TypeSyntax::Invalid { .. } => None,
        syntax::TypeSyntax::Builtin { kind, .. } => {
            Some(ComptimeTypeIr::Named(kind.name().to_string()))
        }
        syntax::TypeSyntax::Named { name, .. } => Some(ComptimeTypeIr::Named(name.clone())),
        syntax::TypeSyntax::Path { segments, .. } => Some(ComptimeTypeIr::Named(
            display_syntax_path_segments(segments),
        )),
        syntax::TypeSyntax::Call {
            callee, args, span, ..
        } => Some(ComptimeTypeIr::Call {
            callee: callee.iter().map(|segment| segment.name.clone()).collect(),
            args: args
                .iter()
                .map(lower_comptime_expr)
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::TypeSyntax::BuiltinCall {
            builtin,
            args,
            span,
        } => Some(ComptimeTypeIr::BuiltinCall {
            builtin: builtin.name.clone(),
            args: args
                .iter()
                .map(lower_comptime_expr)
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(ComptimeTypeIr::Slice {
            element: Box::new(lower_comptime_type(element)?),
            allocator: match allocator {
                Some(expr) => Some(Box::new(lower_comptime_expr(expr)?)),
                None => None,
            },
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        syntax::TypeSyntax::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(ComptimeTypeIr::UnknownArray {
            element: Box::new(lower_comptime_type(element)?),
            allocator: match allocator {
                Some(expr) => Some(Box::new(lower_comptime_expr(expr)?)),
                None => None,
            },
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        syntax::TypeSyntax::FixedArray { element, len, .. } => Some(ComptimeTypeIr::FixedArray {
            element: Box::new(lower_comptime_type(element)?),
            len: *len,
        }),
        syntax::TypeSyntax::Option { inner, .. } => Some(ComptimeTypeIr::Option(Box::new(
            lower_comptime_type(inner)?,
        ))),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Some(ComptimeTypeIr::ErrorUnion(
            Box::new(lower_comptime_type(error)?),
            Box::new(lower_comptime_type(payload)?),
        )),
        syntax::TypeSyntax::Pointer {
            pointee,
            allocator,
            mutable,
            ..
        } => Some(ComptimeTypeIr::Pointer {
            pointee: Box::new(lower_comptime_type(pointee)?),
            allocator: match allocator {
                Some(expr) => Some(Box::new(lower_comptime_expr(expr)?)),
                None => None,
            },
            mutable: *mutable,
        }),
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => Some(ComptimeTypeIr::Proc {
            params: params
                .iter()
                .map(|param| Some((param.name.clone(), lower_comptime_type(&param.ty)?)))
                .collect::<Option<Vec<_>>>()?,
            return_type: Box::new(match return_type {
                Some(return_type) => lower_comptime_type(return_type)?,
                None => ComptimeTypeIr::Named("void".to_string()),
            }),
        }),
    }
}
