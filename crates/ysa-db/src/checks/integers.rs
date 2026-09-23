//! Restrict explicit integer type spellings without constraining inference.

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::syntax_visit::{self, SyntaxVisitor};
use ysa_syntax::{BuiltinTypeSyntax, ExprSyntax, ModuleSyntax, TypeSyntax};

pub(super) fn check(module: &ModuleSyntax, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    IntegerVisitor { path, diagnostics }.visit_module(module);
}

struct IntegerVisitor<'a> {
    path: &'a str,
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl IntegerVisitor<'_> {
    fn spelling(&mut self, name: &str, span: Span) {
        if matches!(name, "usize" | "isize") {
            self.diagnostics.push(super::violation(
                self.path.to_owned(),
                span,
                format!("checks.require_fixed_width_integers: replace `{name}` with an explicit-width integer type, such as `u64` or `i64`"),
            ));
        }
    }
}

impl<'syntax> SyntaxVisitor<'syntax> for IntegerVisitor<'_> {
    fn visit_type(&mut self, ty: &'syntax TypeSyntax) {
        match ty {
            TypeSyntax::Named { name, span } => self.spelling(name, *span),
            TypeSyntax::Builtin {
                kind: kind @ (BuiltinTypeSyntax::USize | BuiltinTypeSyntax::ISize),
                span,
            } => self.spelling(kind.name(), *span),
            _ => syntax_visit::walk_type(self, ty),
        }
    }

    fn visit_expr(&mut self, expr: &'syntax ExprSyntax) {
        if let ExprSyntax::Name(name) = expr {
            // Primitive names cannot be rebound, including in type arguments and aliases.
            self.spelling(&name.name, name.span);
        } else {
            syntax_visit::walk_expr(self, expr);
        }
    }
}
