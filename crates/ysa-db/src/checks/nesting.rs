//! Lexical nesting is measured in original bodies, before specialization or lowering.

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::syntax_visit::{self, SyntaxVisitor};
use ysa_syntax::{ExprSyntax, ForSourceSyntax, ItemSyntax, ModuleSyntax, ProcSyntax, StmtSyntax};

pub(super) fn check(
    module: &ModuleSyntax,
    path: &str,
    limit: u32,
    diagnostics: &mut Vec<Diagnostic>,
) {
    NestingVisitor {
        path,
        limit,
        depth: 0,
        diagnostics,
    }
    .visit_module(module);
}

struct NestingVisitor<'a> {
    path: &'a str,
    limit: u32,
    depth: usize,
    diagnostics: &'a mut Vec<Diagnostic>,
}

impl NestingVisitor<'_> {
    fn enter(&mut self, span: Span, kind: &str) {
        self.depth += 1;
        if self.depth > self.limit as usize {
            self.diagnostics.push(super::violation(
                self.path.to_owned(),
                span,
                format!(
                    "checks.max_nesting: `{kind}` body has nesting depth {}; maximum is {}",
                    self.depth, self.limit
                ),
            ));
        }
    }
}

impl<'syntax> SyntaxVisitor<'syntax> for NestingVisitor<'_> {
    fn visit_proc(&mut self, proc: &'syntax ProcSyntax) {
        // A method declared inside a generic factory starts its own nesting count.
        let enclosing_depth = std::mem::replace(&mut self.depth, 0);
        syntax_visit::walk_proc(self, proc);
        self.depth = enclosing_depth;
    }

    fn visit_item(&mut self, item: &'syntax ItemSyntax) {
        if matches!(item, ItemSyntax::Test(_)) {
            let enclosing_depth = std::mem::replace(&mut self.depth, 0);
            syntax_visit::walk_item(self, item);
            self.depth = enclosing_depth;
        } else {
            syntax_visit::walk_item(self, item);
        }
    }

    fn visit_stmt(&mut self, statement: &'syntax StmtSyntax) {
        match statement {
            StmtSyntax::Match(statement) => {
                self.visit_expr(&statement.value);
                self.enter(statement.keyword_span, "match");
                for arm in &statement.arms {
                    if let Some(guard) = &arm.guard {
                        self.visit_expr(guard);
                    }
                    syntax_visit::walk_block(self, &arm.block);
                }
            }
            StmtSyntax::For(statement) => {
                match &statement.source {
                    ForSourceSyntax::Expr(expr) => self.visit_expr(expr),
                    ForSourceSyntax::Range { start, end, .. } => {
                        self.visit_expr(start);
                        self.visit_expr(end);
                    }
                }
                self.enter(statement.keyword_span, "for");
                syntax_visit::walk_block(self, &statement.body);
            }
            StmtSyntax::While(statement) => {
                self.visit_expr(&statement.condition);
                self.enter(statement.keyword_span, "while");
                syntax_visit::walk_block(self, &statement.body);
            }
            StmtSyntax::Defer {
                block,
                span,
                error_only,
            } => {
                self.enter(*span, if *error_only { "errdefer" } else { "defer" });
                syntax_visit::walk_block(self, block);
            }
            StmtSyntax::Asm(_)
            | StmtSyntax::Binding(_)
            | StmtSyntax::Assign(_)
            | StmtSyntax::Give { .. }
            | StmtSyntax::Return { .. }
            | StmtSyntax::Discard { .. }
            | StmtSyntax::Expr(_)
            | StmtSyntax::Break { .. }
            | StmtSyntax::Continue { .. } => {
                syntax_visit::walk_stmt(self, statement);
                return;
            }
        }
        self.depth -= 1;
    }

    fn visit_expr(&mut self, expr: &'syntax ExprSyntax) {
        if let ExprSyntax::Catch {
            keyword_span,
            expr,
            block,
            ..
        } = expr
        {
            self.visit_expr(expr);
            self.enter(*keyword_span, "catch");
            syntax_visit::walk_block(self, block);
            self.depth -= 1;
        } else {
            syntax_visit::walk_expr(self, expr);
        }
    }
}
