//! Literal expression helpers.
use super::{Analyzer, Expr, ExprAnalysisCtx, ExprKind, ScopeStack, Type, Value};
use std::sync::Arc;
use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

impl Analyzer {
    pub(super) fn type_expr(expr_id: super::ExprId, value: Type, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Builtin(syntax::BuiltinKind::InternalTypeExpr),
            ty: Type::Type,
            const_value: Some(Value::Type(value)),
            resolved_to: None,
        }
    }

    pub(super) fn int_expr(expr_id: super::ExprId, value: i64, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Int(value),
            ty: Type::ConstInt,
            const_value: Some(Value::Int(value)),
            resolved_to: None,
        }
    }

    pub(super) fn float_expr(expr_id: super::ExprId, bits: u64, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Float(bits),
            ty: Type::ConstFloat,
            const_value: Some(Value::Float(bits)),
            resolved_to: None,
        }
    }

    pub(super) fn bool_expr(expr_id: super::ExprId, value: bool, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::Bool(value),
            ty: Type::Bool,
            const_value: Some(Value::Bool(value)),
            resolved_to: None,
        }
    }

    pub(super) fn string_expr(expr_id: super::ExprId, value: String, span: Span) -> Expr {
        Expr {
            expr_id,
            span,
            kind: ExprKind::String(value.clone()),
            ty: Type::String,
            const_value: Some(Value::String(value)),
            resolved_to: None,
        }
    }

    pub(super) fn analyze_array_value_expr(
        &mut self,
        expr_id: super::ExprId,
        values: &[syntax::ExprSyntax],
        span: &Span,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        let values = values
            .iter()
            .map(|value| self.analyze_expr(value, ctx, env))
            .collect::<Vec<_>>();
        let element_ty = values
            .first()
            .map_or(Type::Unknown, |value| value.ty.clone());
        for value in values.iter().skip(1) {
            if !super::types::types_compatible_with_value(&element_ty, &value.ty, None) {
                let (expected, actual) = Type::display_mismatch(&element_ty, &value.ty);
                self.diagnostics
                    .push(Diagnostic::array_element_type_mismatch(
                        expected,
                        actual,
                        Some(value.span),
                    ));
            }
        }
        let const_value = values
            .iter()
            .map(|value| value.const_value.clone())
            .collect::<Option<Vec<_>>>()
            .map(Value::Array);
        let len = values.len() as u64;
        Expr {
            expr_id,
            span: *span,
            kind: ExprKind::ArrayValueLiteral(values),
            ty: Type::FixedArray {
                element: Arc::new(element_ty),
                len,
            },
            const_value,
            resolved_to: None,
        }
    }
}
