//! Tag-value, error-propagation, unary, and binary expression analysis.
use super::expr::tag_const_value;
use super::{
    AggregateKind, Analyzer, Binding, BodyAnalysisCtx, Expr, ExprAnalysisCtx, ExprKind,
    LoweredBinarySyntax, ScopeStack, Type, Value, analyze_binary_expr, analyze_compare_expr,
    block_guarantees_give_or_return, current_proc_error_type, lower_binary_syntax,
    type_mismatch_guidance, types_compatible_with_value,
};
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

/// The IEEE 754 sign bit of the `f64` storage that float values use.
const FLOAT_SIGN_BIT: u64 = 1 << 63;

impl Analyzer {
    /// Analyzes unary `-`.
    ///
    /// A constant folds with the operand's checked arithmetic. A runtime signed
    /// integer becomes checked `0 - x`, so `-MIN` traps like any other overflow
    /// in `-`. A runtime float becomes `-0.0 -. x`, which flips the sign of every
    /// value including zeros (`-(0.0)` is `-0.0`). Unsigned operands have no
    /// negation and are a located error.
    pub(super) fn analyze_neg_expr(
        &mut self,
        expr_id: super::ExprId,
        expr: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(expr, ctx, env);
        let negated = |kind, ty, const_value| Expr {
            expr_id,
            span: *span,
            kind,
            ty,
            const_value,
            resolved_to: None,
        };
        match (&inner.const_value, &inner.ty) {
            (_, ty) if matches!(crate::integer::layout(ty), Some((_, false))) => {
                self.diagnostics
                    .push(Diagnostic::invalid_unary_negation(ty.display(), *span));
                negated(ExprKind::Int(0), Type::Unknown, None)
            }
            (Some(Value::Int(value)), ty) => {
                if let Ok(value) = crate::integer::binary(ty, crate::BinaryOp::Sub, 0, *value) {
                    negated(ExprKind::Int(value), inner.ty, Some(Value::Int(value)))
                } else {
                    self.diagnostics
                        .push(Diagnostic::const_int_operation_overflow_or_invalid(Some(
                            *span,
                        )));
                    negated(ExprKind::Int(0), Type::Unknown, None)
                }
            }
            (Some(Value::Float(bits)), _) => {
                let bits = bits ^ FLOAT_SIGN_BIT;
                negated(ExprKind::Float(bits), inner.ty, Some(Value::Float(bits)))
            }
            (_, ty) if matches!(crate::integer::layout(ty), Some((_, true))) => {
                let ty = inner.ty.clone();
                let zero = self.negation_operand(ExprKind::Int(0), Value::Int(0), &ty, *span);
                negated(
                    ExprKind::Binary(Box::new(zero), crate::BinaryOp::Sub, Box::new(inner)),
                    ty,
                    None,
                )
            }
            (_, Type::F32 | Type::F64) => {
                let ty = inner.ty.clone();
                let zero = self.negation_operand(
                    ExprKind::Float(FLOAT_SIGN_BIT),
                    Value::Float(FLOAT_SIGN_BIT),
                    &ty,
                    *span,
                );
                negated(
                    ExprKind::Binary(Box::new(zero), crate::BinaryOp::FloatSub, Box::new(inner)),
                    ty,
                    None,
                )
            }
            (_, Type::Unknown) => negated(ExprKind::Int(0), Type::Unknown, None),
            (_, ty) => {
                self.diagnostics
                    .push(Diagnostic::invalid_unary_negation(ty.display(), *span));
                negated(ExprKind::Int(0), Type::Unknown, None)
            }
        }
    }

    /// Builds the constant left operand that `-x` subtracts from.
    fn negation_operand(&mut self, kind: ExprKind, value: Value, ty: &Type, span: Span) -> Expr {
        Expr {
            expr_id: self.alloc_expr_id(),
            span,
            kind,
            ty: ty.clone(),
            const_value: Some(value),
            resolved_to: None,
        }
    }

    pub(super) fn analyze_not_expr(
        &mut self,
        expr_id: super::ExprId,
        expr: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(expr, ctx, env);
        let (ty, const_value) = match inner.const_value {
            Some(Value::Bool(value)) => (Type::Bool, Some(Value::Bool(!value))),
            _ if inner.ty == Type::Bool || inner.ty == Type::Unknown => (Type::Bool, None),
            _ => {
                self.diagnostics.push(Diagnostic::logical_not_requires_bool(
                    inner.ty.display(),
                    Some(*span),
                ));
                (Type::Unknown, None)
            }
        };
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::Not(Box::new(inner)),
            ty,
            const_value,
            resolved_to: None,
        }
    }

    pub(super) fn analyze_logical_expr(
        &mut self,
        expr_id: super::ExprId,
        (lhs, rhs): (&syntax::ExprSyntax, &syntax::ExprSyntax),
        op: syntax::LogicalOpSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let lhs = self.analyze_expr(lhs, ctx, env);
        let rhs = self.analyze_expr(rhs, ctx, env);
        let mut operands_are_bool = true;
        for (operand, side) in [(&lhs, "left"), (&rhs, "right")] {
            if operand.ty != Type::Bool && operand.ty != Type::Unknown {
                self.diagnostics
                    .push(Diagnostic::logical_operator_requires_bool(
                        op.keyword(),
                        side,
                        operand.ty.display(),
                        Some(operand.span),
                    ));
                operands_are_bool = false;
            }
        }
        // Folding follows the runtime short-circuit rule: a deciding left operand
        // fixes the result even when the right operand is not a constant.
        let const_value = match (op, &lhs.const_value, &rhs.const_value) {
            _ if !operands_are_bool => None,
            (syntax::LogicalOpSyntax::And, Some(Value::Bool(false)), _) => Some(Value::Bool(false)),
            (syntax::LogicalOpSyntax::Or, Some(Value::Bool(true)), _) => Some(Value::Bool(true)),
            (_, Some(Value::Bool(_)), Some(Value::Bool(right))) => Some(Value::Bool(*right)),
            _ => None,
        };
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::Logical(Box::new(lhs), op, Box::new(rhs)),
            ty: if operands_are_bool {
                Type::Bool
            } else {
                Type::Unknown
            },
            const_value,
            resolved_to: None,
        }
    }

    pub(super) fn analyze_tag_value_expr(
        &mut self,
        expr_id: super::ExprId,
        callee: &syntax::ExprSyntax,
        value: Option<&syntax::ExprSyntax>,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let syntax::ExprSyntax::Field(base_syntax, field_name) = callee else {
            self.diagnostics
                .push(Diagnostic::invalid_tag_construction(Some(*span)));
            return self.finish_expr(Expr {
                expr_id,
                span: *span,
                kind: ExprKind::OptionNone,
                ty: Type::Unknown,
                const_value: None,
                resolved_to: None,
            });
        };
        let base = self.analyze_expr(base_syntax, ctx, env);
        if let Type::Aggregate(tag) = &base.ty
            && let Some(tag_info) = ctx.struct_table.get_aggregate(tag)
            && matches!(tag_info.kind, AggregateKind::Tag(_))
        {
            let Some(variant_field) = tag_info.fields.get(&field_name.name) else {
                self.diagnostics.push(Diagnostic::unknown_tag_variant(
                    tag.name.as_ref(),
                    field_name.name.as_str(),
                    Some(*span),
                ));
                return self.finish_expr(Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::OptionNone,
                    ty: Type::Unknown,
                    const_value: None,
                    resolved_to: None,
                });
            };
            let value = self.analyze_tag_payload(
                tag,
                &field_name.name,
                &variant_field.ty,
                value,
                *span,
                ctx,
                env,
            );
            let const_value = tag_const_value(tag, &field_name.name, value.as_deref());
            return self.finish_expr(Expr {
                expr_id,
                span: *span,
                kind: ExprKind::TagValueLiteral {
                    tag_name: tag.name.to_string(),
                    variant_name: field_name.name.clone(),
                    value,
                },
                ty: Type::Aggregate(tag.clone()),
                const_value,
                resolved_to: None,
            });
        }
        self.diagnostics
            .push(Diagnostic::invalid_tag_construction(Some(*span)));
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::OptionNone,
            ty: Type::Unknown,
            const_value: None,
            resolved_to: None,
        }
    }

    /// Analyzes the braced payload of `Tag.variant{...}` against the
    /// variant's payload type.
    #[expect(
        clippy::too_many_arguments,
        reason = "the payload check needs the tag, the variant, and the analysis context"
    )]
    fn analyze_tag_payload(
        &mut self,
        tag: &crate::AggregateType,
        variant: &str,
        payload_ty: &Type,
        value: Option<&syntax::ExprSyntax>,
        span: Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Box<Expr>> {
        let Some(value) = value else {
            // `Shape.empty{}` would be a second spelling of `Shape.empty`.
            self.diagnostics.push(if matches!(payload_ty, Type::Unit) {
                Diagnostic::tag_variant_unexpected_payload(tag.name.as_ref(), variant, Some(span))
            } else {
                Diagnostic::tag_variant_missing_payload(
                    tag.name.as_ref(),
                    variant,
                    payload_ty.display(),
                    Some(span),
                )
            });
            return None;
        };
        let value = self.analyze_expr(value, ctx, env);
        let value = self.contextualize_expr_type(value, payload_ty);
        if matches!(payload_ty, Type::Unit) {
            self.diagnostics
                .push(Diagnostic::tag_variant_unexpected_payload(
                    tag.name.as_ref(),
                    variant,
                    Some(span),
                ));
        } else if value.ty != Type::Unknown
            && !types_compatible_with_value(payload_ty, &value.ty, value.const_value.as_ref())
        {
            let (expected, actual) = Type::display_mismatch(payload_ty, &value.ty);
            self.diagnostics
                .push(Diagnostic::tag_variant_payload_type_mismatch(
                    tag.name.as_ref(),
                    variant,
                    expected,
                    actual,
                    Some(span),
                ));
        }
        Some(Box::new(value))
    }

    pub(super) fn analyze_try_expr(
        &mut self,
        expr_id: super::ExprId,
        inner: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if ctx.in_defer {
            self.diagnostics
                .push(Diagnostic::control_flow_in_defer("try", Some(*span)));
        }
        let inner = self.analyze_expr(inner, ctx, env);
        let ty = match &inner.ty {
            Type::ErrorUnion { error, payload } => {
                match current_proc_error_type(ctx.current_proc) {
                    Some(return_error)
                        if types_compatible_with_value(return_error, error, None) =>
                    {
                        payload.as_ref().clone()
                    }
                    Some(return_error) => {
                        let (expected, actual) = Type::display_mismatch(error, return_error);
                        self.diagnostics.push(Diagnostic::try_error_type_mismatch(
                            expected,
                            actual,
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                    None => {
                        self.diagnostics
                            .push(Diagnostic::try_requires_error_union_return(Some(*span)));
                        Type::Unknown
                    }
                }
            }
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::try_requires_error_union(
                    other.display(),
                    Some(*span),
                ));
                Type::Unknown
            }
        };
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::Try(Box::new(inner)),
            ty,
            const_value: None,
            resolved_to: None,
        }
    }

    pub(super) fn analyze_or_else_expr(
        &mut self,
        expr_id: super::ExprId,
        inner: &syntax::ExprSyntax,
        fallback: &syntax::ExprSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let inner = self.analyze_expr(inner, ctx, env);
        let option_inner_ty = match &inner.ty {
            Type::Option(option_inner) => option_inner.as_ref().clone(),
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(Diagnostic::orelse_requires_option(
                    other.display(),
                    Some(*span),
                ));
                Type::Unknown
            }
        };
        let fallback = self.analyze_expr(fallback, ctx, env);
        let fallback = self.contextualize_expr_type(fallback, &option_inner_ty);
        if option_inner_ty != Type::Unknown
            && fallback.ty != Type::Unknown
            && !types_compatible_with_value(
                &option_inner_ty,
                &fallback.ty,
                fallback.const_value.as_ref(),
            )
        {
            let (expected, actual) = Type::display_mismatch(&option_inner_ty, &fallback.ty);
            self.diagnostics
                .push(Diagnostic::orelse_fallback_type_mismatch(
                    expected,
                    actual,
                    type_mismatch_guidance(
                        &option_inner_ty,
                        &fallback.ty,
                        fallback.const_value.as_ref(),
                    ),
                    Some(fallback.span),
                ));
        }
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::OrElse(Box::new(inner), Box::new(fallback)),
            ty: option_inner_ty,
            const_value: None,
            resolved_to: None,
        }
    }

    pub(super) fn analyze_catch_expr(
        &mut self,
        expr_id: super::ExprId,
        expr: &syntax::ExprSyntax,
        handler: (
            Option<&syntax::OptionPatternBindingSyntax>,
            &syntax::BlockSyntax,
        ),
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let (binding, block) = handler;
        let expr = self.analyze_expr(expr, ctx, env);
        let (error_ty, payload_ty) = match &expr.ty {
            Type::ErrorUnion { error, payload } => {
                (error.as_ref().clone(), payload.as_ref().clone())
            }
            Type::Unknown => (Type::Unknown, Type::Unknown),
            other => {
                self.diagnostics
                    .push(Diagnostic::catch_requires_error_union(
                        other.display(),
                        Some(*span),
                    ));
                (Type::Unknown, Type::Unknown)
            }
        };
        let mut catch_env = ScopeStack {
            interner: env.interner.clone(),
            scopes: env.scopes.clone(),
        };
        catch_env.push_scope();
        let binding = match binding {
            Some(syntax::OptionPatternBindingSyntax::Wildcard(_)) | None => None,
            Some(syntax::OptionPatternBindingSyntax::Name(name, binding_span)) => {
                let binding = Binding {
                    name: name.clone(),
                    definition_span: *binding_span,
                    note: None,
                    ty: error_ty.clone(),
                    reassignable: false,
                    mutable: false,
                };
                catch_env.insert(
                    &binding.name,
                    binding.definition_span,
                    binding.ty.clone(),
                    false,
                    false,
                    None,
                );
                Some(binding)
            }
        };
        let block = self.analyze_block(
            block,
            &BodyAnalysisCtx {
                struct_table: ctx.struct_table,
                decl_table: ctx.decl_table,
                heads: ctx.heads,
                local_module: ctx.local_module,
                local_module_id: ctx.local_module_id,
                module_registry: ctx.module_registry,
                lexical_container_id: ctx.lexical_container_id,
                return_type: ctx.return_type,
                give_type: Some(&payload_ty),
                loop_depth: 0,
                current_container_id: ctx.current_container_id,
                current_proc: ctx.current_proc,
                runtime_lowerable: ctx.runtime_lowerable,
                in_defer: ctx.in_defer,
            },
            &mut catch_env,
        );
        if !block_guarantees_give_or_return(&block, ctx.struct_table) {
            self.diagnostics
                .push(Diagnostic::catch_block_must_give_or_return(Some(*span)));
        }
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::Catch {
                expr: Box::new(expr),
                binding: Box::new(binding),
                block,
            },
            ty: payload_ty,
            const_value: None,
            resolved_to: None,
        }
    }

    pub(super) fn analyze_binary_syntax_expr(
        &mut self,
        expr_id: super::ExprId,
        operands: (&syntax::ExprSyntax, &syntax::ExprSyntax),
        op: syntax::BinaryOpSyntax,
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let (lhs, rhs) = operands;
        let lhs = self.analyze_expr(lhs, ctx, env);
        let rhs = self.analyze_expr(rhs, ctx, env);
        match lower_binary_syntax(op) {
            LoweredBinarySyntax::Compare(op) => {
                let (ty, const_value) =
                    analyze_compare_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Compare(Box::new(lhs), op, Box::new(rhs)),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
            LoweredBinarySyntax::NegatedCompare(op) => {
                let (ty, const_value) =
                    analyze_compare_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                let negated = const_value.as_ref().and_then(|value| match value {
                    Value::Bool(value) => Some(Value::Bool(!value)),
                    _ => None,
                });
                let compare = Expr {
                    expr_id: self.alloc_expr_id(),
                    span: *span,
                    kind: ExprKind::Compare(Box::new(lhs), op, Box::new(rhs)),
                    ty: ty.clone(),
                    const_value,
                    resolved_to: None,
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Not(Box::new(compare)),
                    ty,
                    const_value: negated,
                    resolved_to: None,
                }
            }
            LoweredBinarySyntax::Binary(op) => {
                let (ty, const_value) =
                    analyze_binary_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Binary(Box::new(lhs), op, Box::new(rhs)),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
        }
    }
}
