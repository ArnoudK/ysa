//! Applies comptime frames to syntax and materializes specialized syntax trees.

use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_syntax as syntax;

use crate::{ProcHead, Type};

use super::{
    ComptimeExprIr, ComptimeFrame, ComptimeValue, display_comptime_value,
    display_syntax_path_segments, format_comptime_arg_syntax, type_syntax_from_semantic_type,
};

pub(super) fn instantiate_const_syntax(
    item: &syntax::ConstSyntax,
    frame: &ComptimeFrame,
) -> syntax::ConstSyntax {
    syntax::ConstSyntax {
        name: item.name.clone(),
        name_span: item.name_span,
        note: item.note.clone(),
        ty: item
            .ty
            .as_ref()
            .map(|ty| instantiate_type_syntax(ty, frame)),
        value: instantiate_expr_syntax(&item.value, frame),
    }
}

pub(super) fn instantiate_proc_syntax(
    proc: &syntax::ProcSyntax,
    frame: &ComptimeFrame,
) -> syntax::ProcSyntax {
    syntax::ProcSyntax {
        name: proc.name.clone(),
        name_span: proc.name_span,
        note: proc.note.clone(),
        comptime: proc.comptime,
        params: proc
            .params
            .iter()
            .map(|param| syntax::ParamSyntax {
                mutable: param.mutable,
                name: param.name.clone(),
                name_span: param.name_span,
                ty: instantiate_type_syntax(&param.ty, frame),
            })
            .collect(),
        params_trailing_comma: proc.params_trailing_comma,
        return_type: proc
            .return_type
            .as_ref()
            .map(|ty| instantiate_type_syntax(ty, frame)),
        body: instantiate_block_syntax(&proc.body, frame),
    }
}

/// Public instantiate proc syntax with type args semantic operation.
#[must_use]
pub fn instantiate_proc_syntax_with_type_args(
    proc: &syntax::ProcSyntax,
    proc_head: &ProcHead,
    type_args: &[(String, Type)],
    call_span: Span,
) -> syntax::ProcSyntax {
    let mut locals = HashMap::with_capacity(type_args.len());
    let mut local_type_syntaxes = HashMap::with_capacity(type_args.len());
    let mut arg_displays = Vec::with_capacity(type_args.len());
    for (name, ty) in type_args {
        locals.insert(name.clone(), ComptimeValue::Type(ty.clone()));
        if let Some(syntax) = type_syntax_from_semantic_type(ty, Span::new(0, 0)) {
            local_type_syntaxes.insert(name.clone(), syntax);
        }
        arg_displays.push(ty.display());
    }
    let frame = ComptimeFrame {
        proc_head: proc_head.clone(),
        scope_module: proc_head.canonical_path.module.clone(),
        scope_container_id: proc_head.container_id,
        locals,
        local_type_syntaxes,
        give_type: None,
        loop_path: Vec::new(),
        arg_displays,
        arg_keys: type_args
            .iter()
            .map(|(_, ty)| {
                super::identity::ComptimeArgKey::Type(crate::specialization_key_for_type(ty))
            })
            .collect(),
        call_span,
    };
    instantiate_proc_syntax(proc, &frame)
}

pub(super) fn instantiate_block_syntax(
    block: &syntax::BlockSyntax,
    frame: &ComptimeFrame,
) -> syntax::BlockSyntax {
    syntax::BlockSyntax {
        statements: block
            .statements
            .iter()
            .map(|statement| instantiate_stmt_syntax(statement, frame))
            .collect(),
        span: block.span,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "every statement kind is instantiated explicitly"
)]
pub(super) fn instantiate_stmt_syntax(
    statement: &syntax::StmtSyntax,
    frame: &ComptimeFrame,
) -> syntax::StmtSyntax {
    match statement {
        syntax::StmtSyntax::Asm(asm) => syntax::StmtSyntax::Asm(syntax::AsmStatementSyntax {
            template_lines: asm.template_lines.clone(),
            template_span: asm.template_span,
            operands: asm
                .operands
                .iter()
                .map(|operand| syntax::AsmOperandSyntax {
                    direction: operand.direction,
                    register: operand.register.clone(),
                    register_span: operand.register_span,
                    value: instantiate_expr_syntax(&operand.value, frame),
                })
                .collect(),
            clobbers: asm.clobbers.clone(),
            noreturn: asm.noreturn,
            contract: asm.contract,
            span: asm.span,
        }),
        syntax::StmtSyntax::Binding(binding) => {
            syntax::StmtSyntax::Binding(syntax::BindingSyntax {
                reassignable: binding.reassignable,
                mutable: binding.mutable,
                name: binding.name.clone(),
                name_span: binding.name_span,
                note: binding.note.clone(),
                ty: binding
                    .ty
                    .as_ref()
                    .map(|ty| instantiate_type_syntax(ty, frame)),
                value: instantiate_expr_syntax(&binding.value, frame),
            })
        }
        syntax::StmtSyntax::Assign(assign) => syntax::StmtSyntax::Assign(syntax::AssignSyntax {
            target: instantiate_place_syntax(&assign.target, frame),
            value: instantiate_expr_syntax(&assign.value, frame),
        }),
        syntax::StmtSyntax::Match(match_stmt) => syntax::StmtSyntax::Match(syntax::MatchSyntax {
            keyword_span: match_stmt.keyword_span,
            value: instantiate_expr_syntax(&match_stmt.value, frame),
            arms: match_stmt
                .arms
                .iter()
                .map(|arm| syntax::MatchArmSyntax {
                    pattern: arm.pattern.clone(),
                    guard: arm
                        .guard
                        .as_ref()
                        .map(|guard| instantiate_expr_syntax(guard, frame)),
                    block: instantiate_block_syntax(&arm.block, frame),
                })
                .collect(),
        }),
        syntax::StmtSyntax::For(for_stmt) => syntax::StmtSyntax::For(syntax::ForSyntax {
            keyword_span: for_stmt.keyword_span,
            label: for_stmt.label.clone(),
            source: match &for_stmt.source {
                syntax::ForSourceSyntax::Expr(expr) => {
                    syntax::ForSourceSyntax::Expr(instantiate_expr_syntax(expr, frame))
                }
                syntax::ForSourceSyntax::Range {
                    start,
                    end,
                    inclusive,
                } => syntax::ForSourceSyntax::Range {
                    start: instantiate_expr_syntax(start, frame),
                    end: instantiate_expr_syntax(end, frame),
                    inclusive: *inclusive,
                },
            },
            bindings: for_stmt.bindings.clone(),
            body: instantiate_block_syntax(&for_stmt.body, frame),
        }),
        syntax::StmtSyntax::While(while_stmt) => syntax::StmtSyntax::While(syntax::WhileSyntax {
            keyword_span: while_stmt.keyword_span,
            label: while_stmt.label.clone(),
            condition: instantiate_expr_syntax(&while_stmt.condition, frame),
            body: instantiate_block_syntax(&while_stmt.body, frame),
        }),
        syntax::StmtSyntax::Defer {
            block,
            span,
            error_only,
        } => syntax::StmtSyntax::Defer {
            error_only: *error_only,
            block: instantiate_block_syntax(block, frame),
            span: *span,
        },
        syntax::StmtSyntax::Break { label, span } => syntax::StmtSyntax::Break {
            label: label.clone(),
            span: *span,
        },
        syntax::StmtSyntax::Continue { label, span } => syntax::StmtSyntax::Continue {
            label: label.clone(),
            span: *span,
        },
        syntax::StmtSyntax::Give { value, span } => syntax::StmtSyntax::Give {
            value: value
                .as_ref()
                .map(|value| instantiate_expr_syntax(value, frame)),
            span: *span,
        },
        syntax::StmtSyntax::Return { value, span } => syntax::StmtSyntax::Return {
            value: value
                .as_ref()
                .map(|expr| instantiate_expr_syntax(expr, frame)),
            span: *span,
        },
        syntax::StmtSyntax::Discard { value, span } => syntax::StmtSyntax::Discard {
            value: instantiate_expr_syntax(value, frame),
            span: *span,
        },
        syntax::StmtSyntax::Expr(expr) => {
            syntax::StmtSyntax::Expr(instantiate_expr_syntax(expr, frame))
        }
    }
}

pub(super) fn instantiate_place_syntax(
    place: &syntax::PlaceSyntax,
    frame: &ComptimeFrame,
) -> syntax::PlaceSyntax {
    syntax::PlaceSyntax {
        root: place.root.clone(),
        root_span: place.root_span,
        projections: place
            .projections
            .iter()
            .map(|projection| match projection {
                syntax::PlaceProjectionSyntax::Deref(span) => {
                    syntax::PlaceProjectionSyntax::Deref(*span)
                }
                syntax::PlaceProjectionSyntax::Field(name, span) => {
                    syntax::PlaceProjectionSyntax::Field(name.clone(), *span)
                }
                syntax::PlaceProjectionSyntax::Index(expr, span) => {
                    syntax::PlaceProjectionSyntax::Index(
                        instantiate_expr_syntax(expr, frame),
                        *span,
                    )
                }
            })
            .collect(),
    }
}

pub(super) fn instantiate_type_syntax(
    ty: &syntax::TypeSyntax,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    match ty {
        syntax::TypeSyntax::Resolved { .. } => ty.clone(),
        syntax::TypeSyntax::Invalid { span } => syntax::TypeSyntax::Invalid { span: *span },
        syntax::TypeSyntax::Builtin { kind, span } => syntax::TypeSyntax::Builtin {
            kind: kind.clone(),
            span: *span,
        },
        syntax::TypeSyntax::Named { name, span } => frame
            .locals
            .get(name)
            .and_then(|value| comptime_value_to_type_syntax(value, *span))
            .or_else(|| frame.local_type_syntaxes.get(name).cloned())
            .unwrap_or_else(|| syntax::TypeSyntax::Named {
                name: name.clone(),
                span: *span,
            }),
        syntax::TypeSyntax::Path { segments, span } => syntax::TypeSyntax::Path {
            segments: segments.clone(),
            span: *span,
        },
        syntax::TypeSyntax::Call {
            callee,
            callee_span,
            args,
            span,
        } => instantiate_type_call(callee, *callee_span, args, *span, frame),
        syntax::TypeSyntax::BuiltinCall {
            builtin,
            args,
            span,
        } => instantiate_builtin_type_call(builtin, args, *span, frame),
        syntax::TypeSyntax::Slice {
            span,
            zero_terminated,
            mutable,
            element,
        } => instantiate_slice_type(*span, *zero_terminated, *mutable, element, frame),
        syntax::TypeSyntax::UnknownArray {
            span,
            zero_terminated,
            mutable,
            element,
        } => syntax::TypeSyntax::UnknownArray {
            span: *span,
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(instantiate_type_syntax(element, frame)),
        },
        syntax::TypeSyntax::FixedArray { span, len, element } => {
            instantiate_fixed_array_type(*span, *len, element, frame)
        }
        syntax::TypeSyntax::Option { span, inner } => instantiate_option_type(*span, inner, frame),
        syntax::TypeSyntax::ErrorUnion {
            span,
            error,
            payload,
        } => syntax::TypeSyntax::ErrorUnion {
            span: *span,
            error: Box::new(instantiate_type_syntax(error, frame)),
            payload: Box::new(instantiate_type_syntax(payload, frame)),
        },
        syntax::TypeSyntax::Pointer {
            span,
            mutable,
            pointee,
        } => syntax::TypeSyntax::Pointer {
            span: *span,
            mutable: *mutable,
            pointee: Box::new(instantiate_type_syntax(pointee, frame)),
        },
        syntax::TypeSyntax::Proc {
            span,
            params,
            params_trailing_comma,
            return_type,
        } => instantiate_proc_type(
            *span,
            params,
            *params_trailing_comma,
            return_type.as_deref(),
            frame,
        ),
    }
}

fn instantiate_option_type(
    span: Span,
    inner: &syntax::TypeSyntax,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    syntax::TypeSyntax::Option {
        span,
        inner: Box::new(instantiate_type_syntax(inner, frame)),
    }
}

fn instantiate_fixed_array_type(
    span: Span,
    len: u64,
    element: &syntax::TypeSyntax,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    syntax::TypeSyntax::FixedArray {
        span,
        len,
        element: Box::new(instantiate_type_syntax(element, frame)),
    }
}

fn instantiate_slice_type(
    span: Span,
    zero_terminated: bool,
    mutable: bool,
    element: &syntax::TypeSyntax,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    syntax::TypeSyntax::Slice {
        span,
        zero_terminated,
        mutable,
        element: Box::new(instantiate_type_syntax(element, frame)),
    }
}

fn instantiate_type_call(
    callee: &[syntax::NameExprSyntax],
    callee_span: Span,
    args: &[syntax::ExprSyntax],
    span: Span,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    syntax::TypeSyntax::Call {
        callee: callee.to_vec(),
        callee_span,
        args: args
            .iter()
            .map(|arg| instantiate_expr_syntax(arg, frame))
            .collect(),
        span,
    }
}

fn instantiate_builtin_type_call(
    builtin: &syntax::BuiltinExprSyntax,
    args: &[syntax::ExprSyntax],
    span: Span,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    syntax::TypeSyntax::BuiltinCall {
        builtin: builtin.clone(),
        args: args
            .iter()
            .map(|arg| instantiate_expr_syntax(arg, frame))
            .collect(),
        span,
    }
}

fn instantiate_proc_type(
    span: Span,
    params: &[syntax::ParamSyntax],
    params_trailing_comma: bool,
    return_type: Option<&syntax::TypeSyntax>,
    frame: &ComptimeFrame,
) -> syntax::TypeSyntax {
    syntax::TypeSyntax::Proc {
        span,
        params: params
            .iter()
            .map(|param| syntax::ParamSyntax {
                mutable: param.mutable,
                name: param.name.clone(),
                name_span: param.name_span,
                ty: instantiate_type_syntax(&param.ty, frame),
            })
            .collect(),
        params_trailing_comma,
        return_type: return_type.map(|ty| Box::new(instantiate_type_syntax(ty, frame))),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "exhaustive syntax reconstruction stays centralized"
)]
pub(super) fn instantiate_expr_syntax(
    expr: &syntax::ExprSyntax,
    frame: &ComptimeFrame,
) -> syntax::ExprSyntax {
    match expr {
        syntax::ExprSyntax::Name(name) => frame
            .locals
            .get(&name.name)
            .and_then(|value| comptime_value_to_expr_syntax(value, name.span))
            .unwrap_or_else(|| syntax::ExprSyntax::Name(name.clone())),
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::Invalid(_) => expr.clone(),
        syntax::ExprSyntax::StructType(members, span) => {
            instantiate_struct_type_expr(members, *span, frame)
        }
        syntax::ExprSyntax::StructValue(ty, fields, span) => {
            instantiate_struct_value_expr(ty, fields, *span, frame)
        }
        syntax::ExprSyntax::FlagsValue(ty, members, span) => syntax::ExprSyntax::FlagsValue(
            instantiate_type_syntax(ty, frame),
            members.clone(),
            *span,
        ),
        syntax::ExprSyntax::ArrayValue(values, span) => {
            instantiate_array_expr(values, *span, frame)
        }
        syntax::ExprSyntax::Type(ty) => {
            syntax::ExprSyntax::Type(instantiate_type_syntax(ty, frame))
        }
        syntax::ExprSyntax::AddressOf(inner, span) => {
            syntax::ExprSyntax::AddressOf(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Deref(inner, span) => {
            syntax::ExprSyntax::Deref(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Field(base, field) => syntax::ExprSyntax::Field(
            Box::new(instantiate_expr_syntax(base, frame)),
            field.clone(),
        ),
        syntax::ExprSyntax::Index(base, index, span) => syntax::ExprSyntax::Index(
            Box::new(instantiate_expr_syntax(base, frame)),
            Box::new(instantiate_expr_syntax(index, frame)),
            *span,
        ),
        syntax::ExprSyntax::SliceRange {
            base,
            start,
            end,
            span,
        } => syntax::ExprSyntax::SliceRange {
            base: Box::new(instantiate_expr_syntax(base, frame)),
            start: Box::new(instantiate_expr_syntax(start, frame)),
            end: end
                .as_ref()
                .map(|end| Box::new(instantiate_expr_syntax(end, frame))),
            span: *span,
        },
        syntax::ExprSyntax::TagValue(callee, value, span) => syntax::ExprSyntax::TagValue(
            Box::new(instantiate_expr_syntax(callee, frame)),
            value
                .as_ref()
                .map(|value| Box::new(instantiate_expr_syntax(value, frame))),
            *span,
        ),
        syntax::ExprSyntax::Call(callee, args, span) => syntax::ExprSyntax::Call(
            Box::new(instantiate_expr_syntax(callee, frame)),
            args.iter()
                .map(|arg| instantiate_expr_syntax(arg, frame))
                .collect(),
            *span,
        ),
        syntax::ExprSyntax::Not(inner, span) => {
            syntax::ExprSyntax::Not(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Try(inner, span) => {
            syntax::ExprSyntax::Try(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::OrElse(lhs, rhs, span) => syntax::ExprSyntax::OrElse(
            Box::new(instantiate_expr_syntax(lhs, frame)),
            Box::new(instantiate_expr_syntax(rhs, frame)),
            *span,
        ),
        syntax::ExprSyntax::Logical(lhs, op, rhs, span) => syntax::ExprSyntax::Logical(
            Box::new(instantiate_expr_syntax(lhs, frame)),
            *op,
            Box::new(instantiate_expr_syntax(rhs, frame)),
            *span,
        ),
        syntax::ExprSyntax::Catch {
            keyword_span,
            expr,
            binding,
            block,
            span,
        } => syntax::ExprSyntax::Catch {
            keyword_span: *keyword_span,
            expr: Box::new(instantiate_expr_syntax(expr, frame)),
            binding: binding.clone(),
            block: instantiate_block_syntax(block, frame),
            span: *span,
        },
        syntax::ExprSyntax::Neg(inner, span) => {
            syntax::ExprSyntax::Neg(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Group(inner, span) => {
            syntax::ExprSyntax::Group(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Binary(lhs, op, rhs, span) => syntax::ExprSyntax::Binary(
            Box::new(instantiate_expr_syntax(lhs, frame)),
            *op,
            Box::new(instantiate_expr_syntax(rhs, frame)),
            *span,
        ),
    }
}

fn instantiate_array_expr(
    values: &[syntax::ExprSyntax],
    span: Span,
    frame: &ComptimeFrame,
) -> syntax::ExprSyntax {
    syntax::ExprSyntax::ArrayValue(
        values
            .iter()
            .map(|value| instantiate_expr_syntax(value, frame))
            .collect(),
        span,
    )
}

fn instantiate_struct_type_expr(
    members: &[syntax::StructMemberSyntax],
    span: Span,
    frame: &ComptimeFrame,
) -> syntax::ExprSyntax {
    syntax::ExprSyntax::StructType(
        members
            .iter()
            .map(|member| match member {
                syntax::StructMemberSyntax::Field(field) => {
                    syntax::StructMemberSyntax::Field(syntax::FieldSyntax {
                        name: field.name.clone(),
                        name_span: field.name_span,
                        mutable: field.mutable,
                        ty: instantiate_type_syntax(&field.ty, frame),
                    })
                }
                syntax::StructMemberSyntax::Item(item) => {
                    syntax::StructMemberSyntax::Item(instantiate_item_syntax(item, frame))
                }
            })
            .collect(),
        span,
    )
}

pub(super) fn instantiate_item_syntax(
    item: &syntax::ItemSyntax,
    frame: &ComptimeFrame,
) -> syntax::ItemSyntax {
    match item {
        syntax::ItemSyntax::Proc(proc) => {
            syntax::ItemSyntax::Proc(instantiate_proc_syntax(proc, frame))
        }
        syntax::ItemSyntax::Const(item) => {
            syntax::ItemSyntax::Const(instantiate_const_syntax(item, frame))
        }
        syntax::ItemSyntax::Public { item, span } => syntax::ItemSyntax::Public {
            item: Box::new(instantiate_item_syntax(item, frame)),
            span: *span,
        },
        _ => item.clone(),
    }
}

fn instantiate_struct_value_expr(
    ty: &syntax::TypeSyntax,
    fields: &[syntax::StructValueFieldSyntax],
    span: Span,
    frame: &ComptimeFrame,
) -> syntax::ExprSyntax {
    syntax::ExprSyntax::StructValue(
        instantiate_type_syntax(ty, frame),
        fields
            .iter()
            .map(|field| syntax::StructValueFieldSyntax {
                name: field.name.clone(),
                name_span: field.name_span,
                value: instantiate_expr_syntax(&field.value, frame),
            })
            .collect(),
        span,
    )
}

pub(super) fn comptime_value_to_expr_syntax(
    value: &ComptimeValue,
    span: Span,
) -> Option<syntax::ExprSyntax> {
    match value {
        ComptimeValue::Enum(value) => {
            Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
                name: value.clone(),
                span,
            }))
        }
        ComptimeValue::Int { value, ty } => integer_expr_syntax(*value, ty, span),
        ComptimeValue::Bool(value) => Some(syntax::ExprSyntax::Bool(*value, span)),
        ComptimeValue::String(value) => Some(syntax::ExprSyntax::String(value.clone(), span)),
        ComptimeValue::Array(values) => Some(syntax::ExprSyntax::ArrayValue(
            values
                .iter()
                .map(|value| comptime_value_to_expr_syntax(value, span))
                .collect::<Option<Vec<_>>>()?,
            span,
        )),
        ComptimeValue::OptionNone => Some(syntax::ExprSyntax::Name(syntax::NameExprSyntax {
            name: "None".to_string(),
            span,
        })),
        ComptimeValue::OptionSome(value) => Some(syntax::ExprSyntax::Call(
            Box::new(syntax::ExprSyntax::Name(syntax::NameExprSyntax {
                name: "Some".to_string(),
                span,
            })),
            vec![comptime_value_to_expr_syntax(value, span)?],
            span,
        )),
        ComptimeValue::ErrorUnion { value, .. } => comptime_value_to_expr_syntax(value, span),
        ComptimeValue::Variant {
            name,
            payload: None,
            ..
        } => Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
            name: name.clone(),
            span,
        })),
        ComptimeValue::Type(_) => {
            comptime_value_to_type_syntax(value, span).and_then(type_syntax_to_expr_syntax)
        }
        ComptimeValue::Unit
        | ComptimeValue::Link(_)
        | ComptimeValue::LinkSet(_)
        | ComptimeValue::StructValue(_)
        | ComptimeValue::Variant {
            payload: Some(_), ..
        }
        | ComptimeValue::StructLiteral { .. } => None,
    }
}

pub(super) fn comptime_value_to_type_syntax(
    value: &ComptimeValue,
    span: Span,
) -> Option<syntax::TypeSyntax> {
    match value {
        ComptimeValue::Type(ty) => type_syntax_from_semantic_type(ty, span),
        _ => None,
    }
}

pub(super) fn type_syntax_to_expr_syntax(ty: syntax::TypeSyntax) -> Option<syntax::ExprSyntax> {
    match ty {
        syntax::TypeSyntax::Builtin { kind, span } => {
            Some(syntax::ExprSyntax::Name(syntax::NameExprSyntax {
                name: kind.name().to_string(),
                span,
            }))
        }
        syntax::TypeSyntax::Named { name, span } => {
            Some(syntax::ExprSyntax::Name(syntax::NameExprSyntax {
                name,
                span,
            }))
        }
        syntax::TypeSyntax::Path { segments, .. } => {
            let mut segments = segments.into_iter();
            let first = segments.next()?;
            let mut expr = syntax::ExprSyntax::Name(first);
            for segment in segments {
                expr = syntax::ExprSyntax::Field(Box::new(expr), segment);
            }
            Some(expr)
        }
        syntax::TypeSyntax::Call {
            callee, args, span, ..
        } => {
            let callee = type_syntax_to_expr_syntax(syntax::TypeSyntax::Path {
                segments: callee,
                span: Span::new(0, 0),
            })?;
            Some(syntax::ExprSyntax::Call(Box::new(callee), args, span))
        }
        syntax::TypeSyntax::BuiltinCall {
            builtin,
            args,
            span,
        } => Some(syntax::ExprSyntax::Call(
            Box::new(syntax::ExprSyntax::Builtin(builtin)),
            args,
            span,
        )),
        syntax::TypeSyntax::Invalid { .. } => None,
        syntax::TypeSyntax::Resolved { .. }
        | syntax::TypeSyntax::Slice { .. }
        | syntax::TypeSyntax::UnknownArray { .. }
        | syntax::TypeSyntax::FixedArray { .. }
        | syntax::TypeSyntax::Option { .. }
        | syntax::TypeSyntax::Pointer { .. }
        | syntax::TypeSyntax::ErrorUnion { .. }
        | syntax::TypeSyntax::Proc { .. } => Some(syntax::ExprSyntax::Type(ty)),
    }
}

pub(super) fn type_syntax_from_comptime_value(value: &ComptimeValue) -> Option<syntax::TypeSyntax> {
    match value {
        ComptimeValue::Type(ty) => type_syntax_from_semantic_type(ty, Span::new(0, 0)),
        _ => None,
    }
}

pub(super) fn comptime_arg_display_in_frame(
    expr: &ComptimeExprIr,
    value: &ComptimeValue,
    frame: &ComptimeFrame,
) -> String {
    type_syntax_from_comptime_value(value)
        .or_else(|| type_syntax_from_comptime_expr_in_frame(expr, frame))
        .map_or_else(
            || display_comptime_value(value),
            |ty| format_type_arg_syntax(&ty),
        )
}

pub(super) fn type_syntax_from_comptime_expr_in_frame(
    expr: &ComptimeExprIr,
    frame: &ComptimeFrame,
) -> Option<syntax::TypeSyntax> {
    match expr {
        ComptimeExprIr::Name(name, _) => frame.local_type_syntaxes.get(name).cloned(),
        _ => None,
    }
}

pub(super) fn format_type_arg_syntax(ty: &syntax::TypeSyntax) -> String {
    match ty {
        syntax::TypeSyntax::Resolved { binding, .. } => binding.name.to_string(),
        syntax::TypeSyntax::Builtin { kind, .. } => kind.name().to_string(),
        syntax::TypeSyntax::Named { name, .. } => name.clone(),
        syntax::TypeSyntax::Path { segments, .. } => display_syntax_path_segments(segments),
        syntax::TypeSyntax::Call { callee, args, .. } => format!(
            "{}({})",
            display_syntax_path_segments(callee),
            display_comptime_arg_syntax_list(args)
        ),
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => format!(
            "@{}({})",
            builtin.name,
            display_comptime_arg_syntax_list(args)
        ),
        _ => format!("{ty:?}"),
    }
}

pub(super) fn display_comptime_arg_syntax_list(args: &[syntax::ExprSyntax]) -> String {
    let mut display = String::new();
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            display.push_str(", ");
        }
        display.push_str(&format_comptime_arg_syntax(arg));
    }
    display
}

// Generated integer expressions retain their type and the full unsigned range.
fn integer_expr_syntax(value: i64, ty: &Type, span: Span) -> Option<syntax::ExprSyntax> {
    if ty == &Type::ConstInt {
        return Some(syntax::ExprSyntax::Int(value, span));
    }
    let type_expr = syntax::ExprSyntax::Type(type_syntax_from_semantic_type(ty, span)?);
    let cast = |value| {
        syntax::ExprSyntax::Call(
            Box::new(syntax::ExprSyntax::Builtin(syntax::BuiltinExprSyntax {
                name: "intCast".into(),
                kind: syntax::BuiltinKind::IntCast,
                span,
            })),
            vec![type_expr.clone(), syntax::ExprSyntax::Int(value, span)],
            span,
        )
    };
    if value < 0 && matches!(ty, Type::U64 | Type::USize) {
        let high = syntax::ExprSyntax::Binary(
            Box::new(cast(1)),
            syntax::BinaryOpSyntax::BitShl,
            Box::new(cast(63)),
            span,
        );
        return Some(syntax::ExprSyntax::Binary(
            Box::new(high),
            syntax::BinaryOpSyntax::BitOr,
            Box::new(cast(value & i64::MAX)),
            span,
        ));
    }
    Some(cast(value))
}
