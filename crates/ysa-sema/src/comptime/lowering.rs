//! Lowers source syntax into the small IR consumed by the comptime VM.

use ysa_syntax as syntax;

use crate::{StructTable, Type, typecheck::analyze_match_pattern, typecheck::syntax_expr_span};

use super::{
    ComptimeExprIr, ComptimeFieldIr, ComptimeLoopIr, ComptimeLoopSourceIr, ComptimeMatchArmIr,
    ComptimeStmtIr, ComptimeStructMemberIr, ComptimeTypeIr, Span, display_syntax_path_segments,
    lower_comptime_callee,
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
            ty: match &binding.ty {
                Some(ty) => Some(lower_comptime_type(ty)?),
                None => None,
            },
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
                        guard: match &arm.guard {
                            Some(guard) => {
                                Some((lower_comptime_expr(guard)?, syntax_expr_span(guard)))
                            }
                            None => None,
                        },
                        block: lower_comptime_body(&arm.block)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        }),
        syntax::StmtSyntax::Return { value, .. } => Some(ComptimeStmtIr::Return(match value {
            Some(expr) => Some(lower_comptime_expr(expr)?),
            None => None,
        })),
        syntax::StmtSyntax::Defer {
            span,
            error_only,
            block,
        } => Some(ComptimeStmtIr::Defer {
            span: *span,
            error_only: *error_only,
            block: lower_comptime_body(block)?,
        }),
        syntax::StmtSyntax::Give { value, .. } => Some(ComptimeStmtIr::Give(match value {
            Some(value) => Some(lower_comptime_expr(value)?),
            None => None,
        })),
        syntax::StmtSyntax::For(statement) => Some(ComptimeStmtIr::Loop(Box::new(
            lower_comptime_for(statement)?,
        ))),
        syntax::StmtSyntax::While(statement) => {
            Some(ComptimeStmtIr::Loop(Box::new(ComptimeLoopIr {
                span: statement.keyword_span,
                label: statement.label.as_ref().map(|(name, _)| name.clone()),
                bindings: Vec::new(),
                source: ComptimeLoopSourceIr::While(Box::new(lower_comptime_expr(
                    &statement.condition,
                )?)),
                body: lower_comptime_body(&statement.body)?,
            })))
        }
        syntax::StmtSyntax::Break { label, span } => Some(ComptimeStmtIr::Break {
            label: label.as_ref().map(|(name, _)| name.clone()),
            span: *span,
        }),
        syntax::StmtSyntax::Continue { label, span } => Some(ComptimeStmtIr::Continue {
            label: label.as_ref().map(|(name, _)| name.clone()),
            span: *span,
        }),
        syntax::StmtSyntax::Asm(_) => None,
    }
}

fn lower_comptime_for(statement: &syntax::ForSyntax) -> Option<ComptimeLoopIr> {
    Some(ComptimeLoopIr {
        span: statement.keyword_span,
        label: statement.label.as_ref().map(|(name, _)| name.clone()),
        bindings: statement
            .bindings
            .iter()
            .map(|binding| binding.name.clone())
            .collect(),
        source: match &statement.source {
            syntax::ForSourceSyntax::Expr(expr) => {
                ComptimeLoopSourceIr::Values(Box::new(lower_comptime_expr(expr)?))
            }
            syntax::ForSourceSyntax::Range {
                start,
                end,
                inclusive,
            } => ComptimeLoopSourceIr::Range {
                start: Box::new(lower_comptime_expr(start)?),
                end: Box::new(lower_comptime_expr(end)?),
                inclusive: *inclusive,
            },
        },
        body: lower_comptime_body(&statement.body)?,
    })
}

fn lower_comptime_logical(
    lhs: &syntax::ExprSyntax,
    op: syntax::LogicalOpSyntax,
    rhs: &syntax::ExprSyntax,
    span: Span,
) -> Option<ComptimeExprIr> {
    Some(ComptimeExprIr::Logical(
        Box::new(lower_comptime_expr(lhs)?),
        op,
        Box::new(lower_comptime_expr(rhs)?),
        span,
    ))
}

fn lower_comptime_struct_type(
    members: &[syntax::StructMemberSyntax],
    span: Span,
) -> Option<ComptimeExprIr> {
    let members = members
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
        .collect::<Option<Vec<_>>>()?;
    Some(ComptimeExprIr::StructType { members, span })
}

pub(super) fn lower_comptime_expr(expr: &syntax::ExprSyntax) -> Option<ComptimeExprIr> {
    match expr {
        syntax::ExprSyntax::Int(value, _) => Some(ComptimeExprIr::Int(*value)),
        syntax::ExprSyntax::Bool(value, _) => Some(ComptimeExprIr::Bool(*value)),
        syntax::ExprSyntax::String(value, _) => Some(ComptimeExprIr::String(value.clone())),
        syntax::ExprSyntax::ArrayValue(values, span) => lower_comptime_array(values, *span),
        syntax::ExprSyntax::StructValue(ty, fields, span) => {
            lower_comptime_struct_value(ty, fields, *span)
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
        syntax::ExprSyntax::StructType(members, span) => lower_comptime_struct_type(members, *span),
        syntax::ExprSyntax::TagValue(base, payload, span) => {
            lower_comptime_tag_value(base, payload.as_deref(), *span)
        }
        syntax::ExprSyntax::Call(callee, args, _) => lower_comptime_call(expr, callee, args),
        syntax::ExprSyntax::Binary(lhs, op, rhs, span) => {
            let lhs = Box::new(lower_comptime_expr(lhs)?);
            let rhs = Box::new(lower_comptime_expr(rhs)?);
            Some(match crate::lower_binary_syntax(*op) {
                crate::LoweredBinarySyntax::Binary(op) => {
                    ComptimeExprIr::Binary(lhs, op, rhs, *span)
                }
                crate::LoweredBinarySyntax::Compare(op) => {
                    ComptimeExprIr::Compare(lhs, op, rhs, *span)
                }
                crate::LoweredBinarySyntax::NegatedCompare(op) => {
                    ComptimeExprIr::Not(Box::new(ComptimeExprIr::Compare(lhs, op, rhs, *span)))
                }
            })
        }
        syntax::ExprSyntax::Neg(expr, span) => Some(ComptimeExprIr::Neg(
            Box::new(lower_comptime_expr(expr)?),
            *span,
        )),
        syntax::ExprSyntax::Not(expr, _) => {
            Some(ComptimeExprIr::Not(Box::new(lower_comptime_expr(expr)?)))
        }
        syntax::ExprSyntax::Group(inner, _) => lower_comptime_expr(inner),
        syntax::ExprSyntax::OrElse(value, fallback, span) => Some(ComptimeExprIr::OrElse(
            Box::new(lower_comptime_expr(value)?),
            Box::new(lower_comptime_expr(fallback)?),
            *span,
        )),
        syntax::ExprSyntax::Logical(lhs, op, rhs, span) => {
            lower_comptime_logical(lhs, *op, rhs, *span)
        }
        syntax::ExprSyntax::Try(value, span) => Some(ComptimeExprIr::Try(
            Box::new(lower_comptime_expr(value)?),
            *span,
        )),
        syntax::ExprSyntax::Catch {
            expr,
            binding,
            block,
            span,
            ..
        } => Some(ComptimeExprIr::Catch {
            value: Box::new(lower_comptime_expr(expr)?),
            binding: match binding {
                Some(syntax::OptionPatternBindingSyntax::Name(name, _)) => Some(name.clone()),
                Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) | None => None,
            },
            block: lower_comptime_body(block)?,
            span: *span,
        }),
        syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::FlagsValue(_, _, _)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::AddressOf(_, _)
        | syntax::ExprSyntax::Deref(_, _)
        | syntax::ExprSyntax::Index(_, _, _)
        | syntax::ExprSyntax::SliceRange { .. }
        | syntax::ExprSyntax::Invalid(_) => None,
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
    ty: &syntax::TypeSyntax,
    fields: &[syntax::StructValueFieldSyntax],
    span: Span,
) -> Option<ComptimeExprIr> {
    Some(ComptimeExprIr::StructValue(
        lower_comptime_type(ty)?,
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
        owner: Box::new(lower_comptime_expr(owner)?),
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
            zero_terminated,
            mutable,
            ..
        } => Some(ComptimeTypeIr::Slice {
            element: Box::new(lower_comptime_type(element)?),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        syntax::TypeSyntax::UnknownArray {
            element,
            zero_terminated,
            mutable,
            ..
        } => Some(ComptimeTypeIr::UnknownArray {
            element: Box::new(lower_comptime_type(element)?),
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
            pointee, mutable, ..
        } => Some(ComptimeTypeIr::Pointer {
            pointee: Box::new(lower_comptime_type(pointee)?),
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
