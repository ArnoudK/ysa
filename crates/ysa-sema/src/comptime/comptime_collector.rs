use ysa_syntax as syntax;

use crate::typecheck::syntax_expr_span;
use crate::{ContainerId, DeclHead, Type};
use syntax::syntax_visit::{self, SyntaxVisitor};

use super::{ComptimeCollectionCtx, lower_comptime_callee};

pub(super) struct RegistrationRequestCollector<'a, 'b> {
    container_id: ContainerId,
    locals: Vec<String>,
    ctx: &'a mut ComptimeCollectionCtx<'a, 'b>,
}

impl<'a, 'b> RegistrationRequestCollector<'a, 'b> {
    pub(super) fn new(ctx: &'a mut ComptimeCollectionCtx<'a, 'b>) -> Self {
        Self {
            container_id: ctx.current_declared.root_container,
            ctx,
            locals: Vec::new(),
        }
    }

    pub(super) fn collect_module(&mut self, module: &syntax::ModuleSyntax) {
        self.collect_items(&module.items, self.ctx.current_declared.root_container);
    }

    pub(super) fn collect_proc_body(
        &mut self,
        proc: &syntax::ProcSyntax,
        container_id: ContainerId,
    ) {
        let previous_container = std::mem::replace(&mut self.container_id, container_id);
        let scope_start = self.locals.len();
        for param in &proc.params {
            self.visit_type(&param.ty);
            self.locals.push(param.name.clone());
        }
        if let Some(ty) = &proc.return_type {
            self.visit_type(ty);
        }
        self.collect_block(&proc.body);
        self.locals.truncate(scope_start);
        self.container_id = previous_container;
    }

    fn collect_items(&mut self, items: &[syntax::ItemSyntax], container_id: ContainerId) {
        for item in items {
            self.collect_item(item, container_id);
        }
    }

    fn collect_item(&mut self, item: &syntax::ItemSyntax, container_id: ContainerId) {
        match item {
            syntax::ItemSyntax::Public { item, .. } => self.collect_item(item, container_id),
            syntax::ItemSyntax::Struct(item) => self.collect_struct(item, container_id),
            syntax::ItemSyntax::Const(item) => self.collect_const(item, container_id),
            syntax::ItemSyntax::Directive(_)
            | syntax::ItemSyntax::Test(_)
            | syntax::ItemSyntax::Tag(_)
            | syntax::ItemSyntax::Flags(_)
            | syntax::ItemSyntax::Protocol(_)
            | syntax::ItemSyntax::Error(_)
            | syntax::ItemSyntax::Opaque(_)
            | syntax::ItemSyntax::Union(_) => {}
            syntax::ItemSyntax::Proc(proc) => self.collect_proc(proc, container_id),
        }
    }

    /// A constant's initializer is compile-time code: when it calls a
    /// `comptime proc` for a value, the whole initializer is evaluated now.
    fn collect_const(&mut self, item: &syntax::ConstSyntax, container_id: ContainerId) {
        self.visit_expr(&item.value);
        if !self.calls_comptime_value_proc(&item.value) {
            return;
        }
        let Some(decl_id) =
            self.ctx
                .current_declared
                .source_heads
                .iter()
                .find_map(|head| match head {
                    DeclHead::Const(head)
                        if head.name == item.name && head.container_id == container_id =>
                    {
                        Some(head.decl_id)
                    }
                    DeclHead::Struct(_)
                    | DeclHead::Protocol(_)
                    | DeclHead::Const(_)
                    | DeclHead::Proc(_) => None,
                })
        else {
            return;
        };
        super::const_eval::collect_comptime_const(item, decl_id, container_id, self.ctx);
    }

    fn calls_comptime_value_proc(&self, expr: &syntax::ExprSyntax) -> bool {
        let mut finder = ComptimeValueCall {
            collector: self,
            found: false,
        };
        finder.visit_expr(expr);
        finder.found
    }

    fn collect_struct(&mut self, item: &syntax::StructSyntax, parent_container_id: ContainerId) {
        let Some(struct_head) = self
            .ctx
            .current_declared
            .source_heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Struct(head)
                    if head.name == item.name
                        && head.parent_container_id == parent_container_id =>
                {
                    Some(head)
                }
                DeclHead::Protocol(_)
                | DeclHead::Const(_)
                | DeclHead::Proc(_)
                | DeclHead::Struct(_) => None,
            })
        else {
            return;
        };
        let previous_container =
            std::mem::replace(&mut self.container_id, struct_head.container_id);
        for member in &item.members {
            match member {
                syntax::StructMemberSyntax::Field(field) => {
                    self.visit_type(&field.ty);
                }
                syntax::StructMemberSyntax::Item(item) => {
                    self.collect_item(item, struct_head.container_id);
                }
            }
        }
        self.container_id = previous_container;
    }

    fn collect_proc(&mut self, proc: &syntax::ProcSyntax, container_id: ContainerId) {
        let Some(proc_head) = self
            .ctx
            .current_declared
            .source_heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Proc(head)
                    if head.name == proc.name && head.container_id == container_id =>
                {
                    Some(head)
                }
                DeclHead::Protocol(_)
                | DeclHead::Struct(_)
                | DeclHead::Const(_)
                | DeclHead::Proc(_) => None,
            })
        else {
            return;
        };
        self.collect_proc_body(proc, proc_head.container_id);
    }

    fn call_is_concrete(&self, callee_root: Option<&str>, args: &[syntax::ExprSyntax]) -> bool {
        let mut dependency = LocalDependency {
            locals: &self.locals,
            found: false,
        };
        if let Some(name) = callee_root {
            dependency.check(name);
        }
        for arg in args {
            dependency.visit_expr(arg);
        }
        !dependency.found
    }

    fn collect_pattern_bindings(&mut self, pattern: &syntax::MatchPatternSyntax) {
        use syntax::MatchPatternSyntax;
        match pattern {
            MatchPatternSyntax::Binding(name, _) => self.locals.push(name.clone()),
            MatchPatternSyntax::TagVariant {
                payload: Some(payload),
                ..
            }
            | MatchPatternSyntax::OptionSome { payload, .. } => {
                self.collect_pattern_bindings(payload);
            }
            MatchPatternSyntax::Struct { fields, .. } => {
                for field in fields {
                    self.collect_pattern_bindings(&field.pattern);
                }
            }
            _ => {}
        }
    }

    fn collect_block(&mut self, block: &syntax::BlockSyntax) {
        let scope_start = self.locals.len();
        syntax_visit::walk_block(self, block);
        self.locals.truncate(scope_start);
    }
}

impl<'s> SyntaxVisitor<'s> for RegistrationRequestCollector<'_, '_> {
    fn visit_item(&mut self, item: &'s syntax::ItemSyntax) {
        self.collect_item(item, self.container_id);
    }

    fn visit_stmt(&mut self, statement: &'s syntax::StmtSyntax) {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                syntax_visit::walk_stmt(self, statement);
                self.locals.push(binding.name.clone());
            }
            syntax::StmtSyntax::Match(stmt) => {
                self.visit_expr(&stmt.value);
                for arm in &stmt.arms {
                    let scope_start = self.locals.len();
                    self.collect_pattern_bindings(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.visit_expr(guard);
                    }
                    self.collect_block(&arm.block);
                    self.locals.truncate(scope_start);
                }
            }
            syntax::StmtSyntax::For(stmt) => {
                match &stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => self.visit_expr(expr),
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        self.visit_expr(start);
                        self.visit_expr(end);
                    }
                }
                let scope_start = self.locals.len();
                self.locals
                    .extend(stmt.bindings.iter().map(|binding| binding.name.clone()));
                self.collect_block(&stmt.body);
                self.locals.truncate(scope_start);
            }
            syntax::StmtSyntax::While(stmt) => {
                self.visit_expr(&stmt.condition);
                self.collect_block(&stmt.body);
            }
            syntax::StmtSyntax::Defer { block, .. } => self.collect_block(block),
            _ => syntax_visit::walk_stmt(self, statement),
        }
    }

    fn visit_type(&mut self, ty: &'s syntax::TypeSyntax) {
        syntax_visit::walk_type(self, ty);
        if let syntax::TypeSyntax::Call {
            callee, args, span, ..
        } = ty
            && self.call_is_concrete(callee.first().map(|segment| segment.name.as_str()), args)
        {
            let callee = callee
                .iter()
                .map(|segment| segment.name.clone())
                .collect::<Vec<_>>();
            super::collect_comptime_call(&callee, self.container_id, args, *span, self.ctx);
        }
    }

    fn visit_expr(&mut self, expr: &'s syntax::ExprSyntax) {
        match expr {
            syntax::ExprSyntax::StructType(members, _) => {
                // Generated member bodies are collected after specialization supplies their container.
                for member in members {
                    if let syntax::StructMemberSyntax::Field(field) = member {
                        self.visit_type(&field.ty);
                    }
                }
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding,
                block,
                ..
            } => {
                self.visit_expr(expr);
                let scope_start = self.locals.len();
                if let Some(syntax::OptionPatternBindingSyntax::Name(name, _)) = binding {
                    self.locals.push(name.clone());
                }
                self.collect_block(block);
                self.locals.truncate(scope_start);
            }
            _ => syntax_visit::walk_expr(self, expr),
        }
        if let syntax::ExprSyntax::Call(callee, args, _) = expr
            && let Some(callee) = lower_comptime_callee(callee)
            && self.call_is_concrete(callee.first().map(String::as_str), args)
            && super::resolve_comptime_proc(
                self.ctx.module_envs,
                &self.ctx.current_declared.module_key,
                self.container_id,
                &callee,
            )
            .is_some_and(|target| target.proc_head.return_type == Type::Type)
        {
            super::collect_comptime_call(
                &callee,
                self.container_id,
                args,
                syntax_expr_span(expr),
                self.ctx,
            );
        }
    }
}

/// Finds a call to a `comptime proc` that returns a value rather than a type.
struct ComptimeValueCall<'c, 'a, 'b> {
    collector: &'c RegistrationRequestCollector<'a, 'b>,
    found: bool,
}

impl<'s> SyntaxVisitor<'s> for ComptimeValueCall<'_, '_, '_> {
    fn visit_expr(&mut self, expr: &'s syntax::ExprSyntax) {
        if self.found {
            return;
        }
        if let syntax::ExprSyntax::Call(callee, _, _) = expr
            && let Some(callee) = lower_comptime_callee(callee)
            && super::resolve_comptime_proc(
                self.collector.ctx.module_envs,
                &self.collector.ctx.current_declared.module_key,
                self.collector.container_id,
                &callee,
            )
            .is_some_and(|target| target.proc_head.return_type != Type::Type)
        {
            self.found = true;
            return;
        }
        syntax_visit::walk_expr(self, expr);
    }
}

/// Calls that use procedure-local values need an execution frame before evaluation.
struct LocalDependency<'a> {
    locals: &'a [String],
    found: bool,
}

impl LocalDependency<'_> {
    fn check(&mut self, name: &str) {
        self.found |= self.locals.iter().any(|local| local == name);
    }
}

impl<'a> SyntaxVisitor<'a> for LocalDependency<'_> {
    fn visit_expr(&mut self, expr: &'a syntax::ExprSyntax) {
        if self.found {
            return;
        }
        if let syntax::ExprSyntax::Name(name) = expr {
            self.check(&name.name);
        }
        syntax_visit::walk_expr(self, expr);
    }

    fn visit_type(&mut self, ty: &'a syntax::TypeSyntax) {
        if self.found {
            return;
        }
        match ty {
            syntax::TypeSyntax::Named { name, .. } => self.check(name),
            syntax::TypeSyntax::Path { segments, .. }
            | syntax::TypeSyntax::Call {
                callee: segments, ..
            } => {
                if let Some(root) = segments.first() {
                    self.check(&root.name);
                }
            }
            _ => {}
        }
        syntax_visit::walk_type(self, ty);
    }
}
