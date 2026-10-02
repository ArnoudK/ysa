use ysa_diagnostics::Span;
use ysa_syntax as syntax;

use crate::model::decl::ProcHead;
use crate::{AllocatorKind, Type};

pub(super) fn type_syntax_from_semantic_type(ty: &Type, span: Span) -> Option<syntax::TypeSyntax> {
    if let Some(kind) = builtin_type_kind(ty) {
        return Some(syntax::TypeSyntax::Builtin { kind, span });
    }

    match ty {
        Type::Slice {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::Slice {
            span,
            allocator: allocator_type_syntax(*allocator, span),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element, span)?),
        }),
        Type::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::UnknownArray {
            span,
            allocator: allocator_type_syntax(*allocator, span),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element, span)?),
        }),
        Type::FixedArray { element, len } => Some(syntax::TypeSyntax::FixedArray {
            span,
            len: *len,
            element: Box::new(type_syntax_from_semantic_type(element, span)?),
        }),
        Type::Option(inner) => Some(syntax::TypeSyntax::Option {
            span,
            inner: Box::new(type_syntax_from_semantic_type(inner, span)?),
        }),
        Type::ErrorUnion { error, payload } => Some(syntax::TypeSyntax::ErrorUnion {
            span,
            error: Box::new(type_syntax_from_semantic_type(error, span)?),
            payload: Box::new(type_syntax_from_semantic_type(payload, span)?),
        }),
        Type::Pointer {
            pointee,
            allocator,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::Pointer {
            span,
            allocator: allocator_type_syntax(*allocator, span),
            mutable: allocator.is_some() || *mutable,
            pointee: Box::new(type_syntax_from_semantic_type(pointee, span)?),
        }),
        Type::Proc {
            params,
            return_type,
        } => Some(syntax::TypeSyntax::Proc {
            span,
            params: params
                .iter()
                .map(|param| syntax::ParamSyntax {
                    mutable: false,
                    name: param.name.clone(),
                    name_span: span,
                    ty: type_syntax_from_semantic_type(&param.ty, span).unwrap_or(
                        syntax::TypeSyntax::Named {
                            name: "_".to_string(),
                            span,
                        },
                    ),
                })
                .collect(),
            params_trailing_comma: false,
            return_type: Some(Box::new(type_syntax_from_semantic_type(return_type, span)?)),
        }),
        Type::Aggregate(aggregate)
            if aggregate.is_resolved() || aggregate.generated_identity.is_some() =>
        {
            Some(syntax::TypeSyntax::Resolved {
                binding: Box::new(syntax::ResolvedTypeSyntax {
                    decl_id: aggregate.decl_id.0,
                    module_key: aggregate.module_key.clone(),
                    generated_identity: aggregate.generated_identity.clone(),
                    name: std::sync::Arc::clone(&aggregate.name),
                }),
                span,
            })
        }
        Type::Aggregate(aggregate) => Some(type_syntax_from_aggregate_name(&aggregate.name, span)),
        _ => None,
    }
}

fn allocator_type_syntax(
    allocator: Option<AllocatorKind>,
    span: Span,
) -> Option<Box<syntax::ExprSyntax>> {
    allocator.map(|allocator| {
        Box::new(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
            name: allocator.display().trim_start_matches('.').to_string(),
            span,
        }))
    })
}

fn builtin_type_kind(ty: &Type) -> Option<syntax::BuiltinTypeSyntax> {
    match ty {
        Type::Type => Some(syntax::BuiltinTypeSyntax::Type),
        Type::Allocator => Some(syntax::BuiltinTypeSyntax::Allocator),
        Type::Gc => Some(syntax::BuiltinTypeSyntax::Gc),
        Type::Abi => Some(syntax::BuiltinTypeSyntax::Abi),
        Type::Link => Some(syntax::BuiltinTypeSyntax::Link),
        Type::LinkSet => Some(syntax::BuiltinTypeSyntax::LinkSet),
        Type::Bool => Some(syntax::BuiltinTypeSyntax::Bool),
        Type::I8 => Some(syntax::BuiltinTypeSyntax::I8),
        Type::I16 => Some(syntax::BuiltinTypeSyntax::I16),
        Type::I32 => Some(syntax::BuiltinTypeSyntax::I32),
        Type::I64 => Some(syntax::BuiltinTypeSyntax::I64),
        Type::U8 => Some(syntax::BuiltinTypeSyntax::U8),
        Type::U16 => Some(syntax::BuiltinTypeSyntax::U16),
        Type::U32 => Some(syntax::BuiltinTypeSyntax::U32),
        Type::U64 => Some(syntax::BuiltinTypeSyntax::U64),
        Type::USize => Some(syntax::BuiltinTypeSyntax::USize),
        Type::ISize => Some(syntax::BuiltinTypeSyntax::ISize),
        Type::F32 => Some(syntax::BuiltinTypeSyntax::F32),
        Type::F64 => Some(syntax::BuiltinTypeSyntax::F64),
        Type::String => Some(syntax::BuiltinTypeSyntax::String),
        Type::Unit => Some(syntax::BuiltinTypeSyntax::Unit),
        Type::Slice { .. }
        | Type::MemoryOrder
        | Type::Atomic(_)
        | Type::UnknownArray { .. }
        | Type::FixedArray { .. }
        | Type::Option(_)
        | Type::ErrorUnion { .. }
        | Type::Pointer { .. }
        | Type::Proc { .. }
        | Type::DynamicProtocol(_)
        | Type::Aggregate(_)
        | Type::Flags { .. }
        | Type::Module(_)
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unknown => None,
    }
}

pub(super) fn display_syntax_path_segments(segments: &[syntax::NameExprSyntax]) -> String {
    let mut display = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            display.push('.');
        }
        display.push_str(&segment.name);
    }
    display
}

fn type_syntax_from_aggregate_name(name: &str, span: Span) -> syntax::TypeSyntax {
    if let Some((callee, args)) = parse_aggregate_call_syntax(name) {
        let callee_segments = callee
            .split('.')
            .map(|segment| syntax::NameExprSyntax {
                name: segment.to_string(),
                span,
            })
            .collect::<Vec<_>>();
        let args = args
            .into_iter()
            .filter_map(|arg| {
                let ty = type_syntax_from_aggregate_name(&arg, span);
                type_syntax_to_expr_syntax(ty)
            })
            .collect::<Vec<_>>();
        return syntax::TypeSyntax::Call {
            callee: callee_segments,
            callee_span: span,
            args,
            span,
        };
    }

    let segments = name
        .split('.')
        .map(|name| syntax::NameExprSyntax {
            name: name.to_string(),
            span,
        })
        .collect::<Vec<_>>();
    if segments.len() == 1 {
        syntax::TypeSyntax::Named {
            name: name.to_string(),
            span,
        }
    } else {
        syntax::TypeSyntax::Path { segments, span }
    }
}

fn parse_aggregate_call_syntax(name: &str) -> Option<(String, Vec<String>)> {
    let trimmed = name.trim();
    if !trimmed.ends_with(')') {
        return None;
    }
    let open_index = trimmed.find('(')?;
    let callee = trimmed[..open_index].trim();
    if callee.is_empty() {
        return None;
    }
    let args_text = &trimmed[open_index + 1..trimmed.len() - 1];
    let args = split_top_level_args(args_text)
        .into_iter()
        .map(|arg| arg.trim().to_string())
        .filter(|arg| !arg.is_empty())
        .collect::<Vec<_>>();
    Some((callee.to_string(), args))
}

fn split_top_level_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(text[start..index].to_string());
                start = index + 1;
            }
            _ => {}
        }
    }
    if start <= text.len() {
        args.push(text[start..].to_string());
    }
    args
}

pub(super) fn proc_syntax_from_head(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
) -> syntax::ProcSyntax {
    let span = Span::new(0, 0);
    let mut proc = proc.clone();
    for (param, head_param) in proc.params.iter_mut().zip(&head.params) {
        if let Some(ty) = type_syntax_from_semantic_type(&head_param.binding.ty, param.name_span) {
            param.ty = ty;
        }
    }
    proc.return_type = match type_syntax_from_semantic_type(&head.return_type, proc.name_span) {
        Some(ty) => Some(ty),
        None if head.return_type == Type::Unit => Some(syntax::TypeSyntax::Named {
            name: "void".to_string(),
            span,
        }),
        None => proc.return_type,
    };
    proc
}

use crate::comptime::instantiate::type_syntax_to_expr_syntax;
