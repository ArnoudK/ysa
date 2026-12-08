//! Central expression dispatch for semantic analysis.

use ysa_syntax as syntax;

use super::{
    Analyzer, Expr, ExprAnalysisCtx, ExprKind, ScopeStack, Type, Value,
    lower_type_in_scope_with_module, syntax_expr_span,
};

impl Analyzer {
    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive expression dispatch stays centralized"
    )]
    pub(super) fn analyze_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if let syntax::ExprSyntax::Group(inner, _) = expr {
            // Grouping only decides how operators associate, so a group is its inner expression.
            return self.analyze_expr(inner, ctx, env);
        }
        let expr_id = self.alloc_expr_id();
        let expr = match expr {
            syntax::ExprSyntax::Int(value, span) => Self::int_expr(expr_id, *value, *span),
            syntax::ExprSyntax::Float(bits, span) => Self::float_expr(expr_id, *bits, *span),
            syntax::ExprSyntax::Bool(value, span) => Self::bool_expr(expr_id, *value, *span),
            syntax::ExprSyntax::String(value, span) => {
                Self::string_expr(expr_id, value.clone(), *span)
            }
            syntax::ExprSyntax::StructType(members, span) => {
                Self::analyze_struct_type_expr(expr_id, members, *span, ctx)
            }
            syntax::ExprSyntax::StructValue(ty, fields, span) => {
                self.analyze_struct_value_expr(expr_id, ty, fields, *span, ctx, env)
            }
            syntax::ExprSyntax::FlagsValue(ty, members, span) => {
                self.analyze_flags_value_expr(expr_id, ty, members, *span, ctx, env)
            }
            syntax::ExprSyntax::Neg(expr, span) => {
                self.analyze_neg_expr(expr_id, expr, span, ctx, env)
            }
            syntax::ExprSyntax::Not(inner, span) => {
                let mut value = self.analyze_not_expr(expr_id, inner, span, ctx, env);
                value.span = syntax_expr_span(expr);
                value
            }
            syntax::ExprSyntax::ArrayValue(values, span) => {
                self.analyze_array_value_expr(expr_id, values, span, ctx, env)
            }
            syntax::ExprSyntax::Name(name) => self.analyze_name_expr(expr_id, name, ctx, env),
            syntax::ExprSyntax::InferredMember(name) => {
                self.analyze_inferred_member_expr(expr_id, name)
            }
            syntax::ExprSyntax::Type(ty) => Self::type_expr(
                expr_id,
                lower_type_in_scope_with_module(
                    ty,
                    ctx.current_container_id,
                    ctx.heads,
                    ctx.decl_table,
                    ctx.local_module,
                    ctx.module_registry,
                ),
                syntax_expr_span(expr),
            ),
            syntax::ExprSyntax::Builtin(builtin) => {
                self.diagnostics
                    .push(ysa_diagnostics::Diagnostic::invalid_builtin_use(
                        builtin.kind.name(),
                        "must be called with its arguments in parentheses",
                        Some(builtin.span),
                    ));
                builtin_callee(expr_id, builtin)
            }
            syntax::ExprSyntax::AddressOf(inner, span) => {
                self.analyze_address_of_expr(expr_id, inner, span, ctx, env)
            }
            syntax::ExprSyntax::Deref(inner, span) => {
                let mut value = self.analyze_deref_expr(expr_id, inner, span, ctx, env);
                value.span = syntax_expr_span(expr);
                value
            }
            syntax::ExprSyntax::Field(base, field) => {
                let mut value = self.analyze_field_expr(expr_id, base, field, ctx, env);
                value.span = syntax::syntax_expr_span(expr);
                value
            }
            syntax::ExprSyntax::Index(base, index, span) => {
                self.analyze_index_expr(expr_id, base, index, span, ctx, env)
            }
            syntax::ExprSyntax::SliceRange {
                base,
                start,
                end,
                span,
            } => self.analyze_slice_range_expr(
                expr_id,
                base,
                (start, end.as_deref()),
                span,
                ctx,
                env,
            ),
            syntax::ExprSyntax::TagValue(callee, value, span) => {
                self.analyze_tag_value_expr(expr_id, callee, value.as_deref(), span, ctx, env)
            }
            syntax::ExprSyntax::Call(callee, args, span) => {
                let mut call = self.analyze_call_expr(expr_id, callee, args, ctx, env);
                call.span = *span;
                call
            }
            syntax::ExprSyntax::Try(inner, span) => {
                self.analyze_try_expr(expr_id, inner, span, ctx, env)
            }
            syntax::ExprSyntax::OrElse(inner, fallback, span) => {
                self.analyze_or_else_expr(expr_id, inner, fallback, span, ctx, env)
            }
            syntax::ExprSyntax::Logical(lhs, op, rhs, span) => {
                self.analyze_logical_expr(expr_id, (lhs, rhs), *op, span, ctx, env)
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding,
                block,
                span,
                ..
            } => self.analyze_catch_expr(expr_id, expr, (binding.as_ref(), block), span, ctx, env),
            syntax::ExprSyntax::Binary(lhs, op, rhs, span) => {
                self.analyze_binary_syntax_expr(expr_id, (lhs, rhs), *op, span, ctx, env)
            }
            // The parser already reported this expression.
            syntax::ExprSyntax::Invalid(span) => unknown_expr(expr_id, *span),
            syntax::ExprSyntax::Group(..) => {
                unreachable!("a group is analyzed as its inner expression before dispatch")
            }
        };
        self.finish_expr(expr)
    }
}

pub(super) fn tag_const_value(
    tag: &crate::AggregateType,
    name: &str,
    value: Option<&Expr>,
) -> Option<Value> {
    Some(Value::Variant {
        tag: tag.clone(),
        name: name.to_string(),
        payload: match value {
            Some(value) => Some(Box::new(value.const_value.clone()?)),
            None => None,
        },
    })
}

pub(super) fn unknown_expr(expr_id: super::ExprId, span: super::Span) -> Expr {
    Expr {
        expr_id,
        span,
        kind: ExprKind::OptionNone,
        ty: Type::Unknown,
        const_value: None,
        resolved_to: None,
    }
}

/// Builds the callee of a builtin call. The builtin itself has no type; the
/// call's type comes from evaluating the builtin with its arguments.
pub(super) fn builtin_callee(expr_id: super::ExprId, builtin: &syntax::BuiltinExprSyntax) -> Expr {
    Expr {
        expr_id,
        span: builtin.span,
        kind: ExprKind::Builtin(builtin.kind.clone()),
        ty: Type::Unknown,
        const_value: Some(Value::Builtin(builtin.kind.clone())),
        resolved_to: None,
    }
}
