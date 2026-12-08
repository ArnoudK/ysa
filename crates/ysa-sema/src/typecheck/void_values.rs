//! A `void` call has no value, so it may only stand as its own statement.

use ysa_diagnostics::{Diagnostic, VoidValueUse};

use crate::sema_visit::{self, SemaVisitor};
use crate::{Block, Expr, ExprKind, Stmt, Type};

/// Reports every `void` expression used where a value is needed.
pub(super) fn check_void_values(body: &Block, diagnostics: &mut Vec<Diagnostic>) {
    VoidValueCheck { diagnostics }.visit_block(body);
}

struct VoidValueCheck<'d> {
    diagnostics: &'d mut Vec<Diagnostic>,
}

impl VoidValueCheck<'_> {
    fn check_value(&mut self, expr: &Expr, usage: VoidValueUse) {
        if expr.ty == Type::Unit {
            self.diagnostics
                .push(Diagnostic::void_value(usage, expr.span));
        }
        sema_visit::walk_expr(self, expr);
    }
}

/// `return value` in an error-union procedure wraps `value` as its success
/// payload; the value written is the payload.
fn unwrap_success(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::ErrorUnionOk(inner) => inner,
        _ => expr,
    }
}

impl<'a> SemaVisitor<'a> for VoidValueCheck<'_> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        match statement {
            // The one place a `void` call belongs.
            Stmt::Expr(expr) => sema_visit::walk_expr(self, expr),
            Stmt::Bind { binding, value, .. } => {
                self.check_value(value, VoidValueUse::Binding(binding.name.clone()));
            }
            Stmt::Discard(value) => self.check_value(value, VoidValueUse::Discard),
            Stmt::Give {
                value: Some(value), ..
            } => self.check_value(
                unwrap_success(value),
                VoidValueUse::Jump("give".to_string()),
            ),
            Stmt::Return {
                value: Some(value), ..
            } => self.check_value(
                unwrap_success(value),
                VoidValueUse::Jump("return".to_string()),
            ),
            _ => sema_visit::walk_stmt(self, statement),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        self.check_value(expr, VoidValueUse::Operand);
    }
}
