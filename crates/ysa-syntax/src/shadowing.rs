//! Lexical shadowing checks use original declarations, before generic specialization.

use std::collections::HashMap;

use crate as syntax;
use crate::syntax_visit::{self, SyntaxVisitor};
use ysa_diagnostics::{Diagnostic, SourceLocation, Span};

pub(super) fn check(module: &syntax::ModuleSyntax, text: &str, diagnostics: &mut Vec<Diagnostic>) {
    ShadowingVisitor {
        text,
        scopes: vec![HashMap::new()],
        labels: Vec::new(),
        diagnostics,
    }
    .visit_module(module);
}

struct ShadowingVisitor<'syntax, 'report> {
    text: &'report str,
    scopes: Vec<HashMap<&'syntax str, Span>>,
    labels: Vec<(&'syntax str, Span)>,
    diagnostics: &'report mut Vec<Diagnostic>,
}

impl<'syntax> ShadowingVisitor<'syntax, '_> {
    fn scoped(&mut self, visit: impl FnOnce(&mut Self)) {
        self.scopes.push(HashMap::new());
        visit(self);
        self.scopes.pop();
    }

    fn bind(&mut self, name: &'syntax str, span: Span) {
        self.bind_as(name, span, false);
    }

    fn bind_as(&mut self, name: &'syntax str, span: Span, in_pattern: bool) {
        if name == "_" {
            return;
        }
        if syntax::BuiltinTypeSyntax::from_name(name).is_some() {
            self.diagnostics
                .push(Diagnostic::shadowed_builtin_type(name, span));
        }
        if let Some(previous) = self.scopes.iter().rev().find_map(|scope| scope.get(name)) {
            self.report(name, span, *previous, in_pattern);
        }
        let Some(scope) = self.scopes.last_mut() else {
            panic!("shadowing check has no lexical scope");
        };
        scope.insert(name, span);
    }

    fn report(&mut self, name: &str, span: Span, previous: Span, in_pattern: bool) {
        let location = SourceLocation::after_prefix(&self.text[..previous.start]);
        self.diagnostics.push(Diagnostic::shadowed_name(
            name, span, previous, location, in_pattern,
        ));
    }

    fn control_scope(&mut self, visit: impl FnOnce(&mut Self)) {
        let labels = std::mem::take(&mut self.labels);
        self.scoped(visit);
        self.labels = labels;
    }

    fn loop_body(
        &mut self,
        label: Option<&'syntax (String, Span)>,
        body: &'syntax syntax::BlockSyntax,
    ) {
        if let Some((name, span)) = label {
            if let Some((_, previous)) = self.labels.iter().rev().find(|(outer, _)| *outer == name)
            {
                self.report(name, *span, *previous, false);
            }
            self.labels.push((name, *span));
        }
        syntax_visit::walk_block(self, body);
        if label.is_some() {
            self.labels.pop();
        }
    }

    fn declare(&mut self, item: &'syntax syntax::ItemSyntax) {
        use syntax::ItemSyntax;
        let (name, span) = match item {
            ItemSyntax::Public { item, .. } => return self.declare(item),
            ItemSyntax::Struct(item) => (&item.name, item.name_span),
            ItemSyntax::Tag(item) => (&item.name, item.name_span),
            ItemSyntax::Union(item) => (&item.name, item.name_span),
            ItemSyntax::Flags(item) => (&item.name, item.name_span),
            ItemSyntax::Error(item) => (&item.name, item.name_span),
            ItemSyntax::Opaque(item) => (&item.name, item.name_span),
            ItemSyntax::Protocol(item) => (&item.name, item.name_span),
            ItemSyntax::Const(item) => (&item.name, item.name_span),
            ItemSyntax::Proc(item) => (&item.name, item.name_span),
            ItemSyntax::Test(_) | ItemSyntax::Directive(_) => return,
        };
        self.bind(name, span);
    }

    fn members(&mut self, members: &'syntax [syntax::StructMemberSyntax]) {
        self.scoped(|visitor| {
            // Container declarations permit forward references. Instance fields require access
            // through a value and do not introduce unqualified names.
            for member in members {
                if let syntax::StructMemberSyntax::Item(item) = member {
                    visitor.declare(item);
                }
            }
            for member in members {
                visitor.visit_struct_member(member);
            }
        });
    }

    fn signature(
        &mut self,
        params: &'syntax [syntax::ParamSyntax],
        return_type: Option<&'syntax syntax::TypeSyntax>,
    ) {
        for param in params {
            self.visit_type(&param.ty);
            self.bind(&param.name, param.name_span);
        }
        if let Some(ty) = return_type {
            self.visit_type(ty);
        }
    }

    fn pattern(&mut self, pattern: &'syntax syntax::MatchPatternSyntax) {
        use syntax::MatchPatternSyntax;
        match pattern {
            MatchPatternSyntax::Binding(name, span) => self.bind_as(name, *span, true),
            MatchPatternSyntax::TagVariant { payload, .. } => {
                if let Some(payload) = payload {
                    self.pattern(payload);
                }
            }
            MatchPatternSyntax::OptionSome { payload, .. } => self.pattern(payload),
            MatchPatternSyntax::Struct { fields, .. } => {
                for field in fields {
                    self.pattern(&field.pattern);
                }
            }
            MatchPatternSyntax::Wildcard(_)
            | MatchPatternSyntax::Int(..)
            | MatchPatternSyntax::IntRange { .. }
            | MatchPatternSyntax::Bool(..)
            | MatchPatternSyntax::String(..)
            | MatchPatternSyntax::OptionNone(_) => {}
        }
    }
}

impl<'syntax> SyntaxVisitor<'syntax> for ShadowingVisitor<'syntax, '_> {
    fn visit_module(&mut self, module: &'syntax syntax::ModuleSyntax) {
        for item in &module.items {
            self.declare(item);
        }
        syntax_visit::walk_module(self, module);
    }

    fn visit_item(&mut self, item: &'syntax syntax::ItemSyntax) {
        match item {
            syntax::ItemSyntax::Struct(item) => self.members(&item.members),
            syntax::ItemSyntax::Test(item) => {
                self.control_scope(|visitor| syntax_visit::walk_block(visitor, &item.body));
            }
            syntax::ItemSyntax::Protocol(item) => {
                self.scoped(|visitor| {
                    for method in &item.methods {
                        visitor.bind(&method.name, method.name_span);
                    }
                    for method in &item.methods {
                        visitor.visit_proc(method);
                    }
                });
            }
            _ => syntax_visit::walk_item(self, item),
        }
    }

    fn visit_proc(&mut self, proc: &'syntax syntax::ProcSyntax) {
        self.control_scope(|visitor| {
            visitor.signature(&proc.params, proc.return_type.as_ref());
            syntax_visit::walk_block(visitor, &proc.body);
        });
    }

    fn visit_stmt(&mut self, statement: &'syntax syntax::StmtSyntax) {
        use syntax::StmtSyntax;
        match statement {
            StmtSyntax::Binding(binding) => {
                // The initializer reads the old environment before introducing its binding.
                syntax_visit::walk_stmt(self, statement);
                self.bind(&binding.name, binding.name_span);
            }
            StmtSyntax::Match(statement) => {
                self.visit_expr(&statement.value);
                for arm in &statement.arms {
                    self.scoped(|visitor| {
                        visitor.pattern(&arm.pattern);
                        if let Some(guard) = &arm.guard {
                            visitor.visit_expr(guard);
                        }
                        syntax_visit::walk_block(visitor, &arm.block);
                    });
                }
            }
            StmtSyntax::For(statement) => {
                match &statement.source {
                    syntax::ForSourceSyntax::Expr(expr) => self.visit_expr(expr),
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        self.visit_expr(start);
                        self.visit_expr(end);
                    }
                }
                self.scoped(|visitor| {
                    for binding in &statement.bindings {
                        visitor.bind(&binding.name, binding.span);
                    }
                    visitor.loop_body(statement.label.as_ref(), &statement.body);
                });
            }
            StmtSyntax::While(statement) => {
                self.visit_expr(&statement.condition);
                self.scoped(|visitor| visitor.loop_body(statement.label.as_ref(), &statement.body));
            }
            StmtSyntax::Defer { block, .. } => {
                self.scoped(|visitor| syntax_visit::walk_block(visitor, block));
            }
            _ => syntax_visit::walk_stmt(self, statement),
        }
    }

    fn visit_expr(&mut self, expr: &'syntax syntax::ExprSyntax) {
        match expr {
            syntax::ExprSyntax::StructType(members, _) => self.members(members),
            syntax::ExprSyntax::Catch {
                expr,
                binding,
                block,
                ..
            } => {
                self.visit_expr(expr);
                self.control_scope(|visitor| {
                    if let Some(syntax::OptionPatternBindingSyntax::Name(name, span)) = binding {
                        visitor.bind(name, *span);
                    }
                    syntax_visit::walk_block(visitor, block);
                });
            }
            _ => syntax_visit::walk_expr(self, expr),
        }
    }

    fn visit_type(&mut self, ty: &'syntax syntax::TypeSyntax) {
        if let syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } = ty
        {
            self.scoped(|visitor| visitor.signature(params, return_type.as_deref()));
        } else {
            syntax_visit::walk_type(self, ty);
        }
    }
}
