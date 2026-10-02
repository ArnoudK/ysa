use ysa_syntax as syntax;

use crate::typecheck::syntax_expr_span;
use crate::{ContainerId, DeclHead, ParamMode, Type};

use super::{ComptimeCollectionCtx, RegistrationRequestCollector, lower_comptime_callee};

impl<'a, 'b> RegistrationRequestCollector<'a, 'b> {
    pub(super) fn new(ctx: &'a mut ComptimeCollectionCtx<'a, 'b>) -> Self {
        Self { ctx }
    }

    pub(super) fn collect_module(&mut self, module: &syntax::ModuleSyntax) {
        self.collect_items(&module.items, self.ctx.current_declared.root_container);
    }

    pub(super) fn collect_proc_body(
        &mut self,
        proc: &syntax::ProcSyntax,
        container_id: ContainerId,
    ) {
        for param in &proc.params {
            self.collect_type(&param.ty, container_id);
        }
        if let Some(return_type) = &proc.return_type {
            self.collect_type(return_type, container_id);
        }
        for statement in &proc.body.statements {
            self.collect_stmt(statement, container_id);
        }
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
            syntax::ItemSyntax::Const(item) => self.collect_expr(&item.value, container_id),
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
        for member in &item.members {
            match member {
                syntax::StructMemberSyntax::Field(field) => {
                    self.collect_type(&field.ty, struct_head.container_id);
                }
                syntax::StructMemberSyntax::Item(item) => {
                    self.collect_item(item, struct_head.container_id);
                }
            }
        }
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
        if proc.comptime
            || proc_head
                .params
                .iter()
                .any(|param| param.mode == ParamMode::Comptime)
        {
            return;
        }
        self.collect_proc_body(proc, proc_head.container_id);
    }

    fn collect_block(&mut self, block: &syntax::BlockSyntax, container_id: ContainerId) {
        for statement in &block.statements {
            self.collect_stmt(statement, container_id);
        }
    }

    fn collect_stmt(&mut self, statement: &syntax::StmtSyntax, container_id: ContainerId) {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                if let Some(ty) = &binding.ty {
                    self.collect_type(ty, container_id);
                }
                self.collect_expr(&binding.value, container_id);
            }
            syntax::StmtSyntax::Assign(assign) => self.collect_expr(&assign.value, container_id),
            syntax::StmtSyntax::Give(value) | syntax::StmtSyntax::Discard { value, .. } => {
                self.collect_expr(value, container_id);
            }
            syntax::StmtSyntax::Match(match_stmt) => {
                self.collect_expr(&match_stmt.value, container_id);
                for arm in &match_stmt.arms {
                    if let Some(guard) = &arm.guard {
                        self.collect_expr(guard, container_id);
                    }
                    self.collect_block(&arm.block, container_id);
                }
            }
            syntax::StmtSyntax::For(for_stmt) => {
                match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => self.collect_expr(expr, container_id),
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        self.collect_expr(start, container_id);
                        self.collect_expr(end, container_id);
                    }
                }
                self.collect_block(&for_stmt.body, container_id);
            }
            syntax::StmtSyntax::While(while_stmt) => {
                self.collect_expr(&while_stmt.condition, container_id);
                self.collect_block(&while_stmt.body, container_id);
            }
            syntax::StmtSyntax::Defer { block, .. } => self.collect_block(block, container_id),
            syntax::StmtSyntax::Return { value, .. } => {
                if let Some(value) = value {
                    self.collect_expr(value, container_id);
                }
            }
            syntax::StmtSyntax::Expr(expr) => self.collect_expr(expr, container_id),
            syntax::StmtSyntax::Asm(_)
            | syntax::StmtSyntax::Break { .. }
            | syntax::StmtSyntax::Continue { .. } => {}
        }
    }

    fn collect_type(&mut self, ty: &syntax::TypeSyntax, container_id: ContainerId) {
        match ty {
            syntax::TypeSyntax::Call {
                callee, args, span, ..
            } => {
                for arg in args {
                    self.collect_expr(arg, container_id);
                }
                let callee = callee
                    .iter()
                    .map(|segment| segment.name.clone())
                    .collect::<Vec<_>>();
                super::collect_comptime_call(&callee, container_id, args, *span, self.ctx);
            }
            syntax::TypeSyntax::BuiltinCall { args, .. } => {
                for arg in args {
                    self.collect_expr(arg, container_id);
                }
            }
            syntax::TypeSyntax::Slice { element, .. }
            | syntax::TypeSyntax::UnknownArray { element, .. }
            | syntax::TypeSyntax::FixedArray { element, .. } => {
                self.collect_type(element, container_id);
            }
            syntax::TypeSyntax::Option { inner, .. } => self.collect_type(inner, container_id),
            syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
                self.collect_type(error, container_id);
                self.collect_type(payload, container_id);
            }
            syntax::TypeSyntax::Pointer { pointee, .. } => self.collect_type(pointee, container_id),
            syntax::TypeSyntax::Proc {
                params,
                return_type,
                ..
            } => {
                for param in params {
                    self.collect_type(&param.ty, container_id);
                }
                if let Some(return_type) = return_type {
                    self.collect_type(return_type, container_id);
                }
            }
            syntax::TypeSyntax::Builtin { .. }
            | syntax::TypeSyntax::Resolved { .. }
            | syntax::TypeSyntax::Invalid { .. }
            | syntax::TypeSyntax::Named { .. }
            | syntax::TypeSyntax::Path { .. } => {}
        }
    }

    fn collect_expr(&mut self, expr: &syntax::ExprSyntax, container_id: ContainerId) {
        match expr {
            syntax::ExprSyntax::StructType(members, _) => {
                for member in members {
                    if let syntax::StructMemberSyntax::Field(field) = member {
                        self.collect_type(&field.ty, container_id);
                    }
                }
            }
            syntax::ExprSyntax::Type(ty) | syntax::ExprSyntax::FlagsValue(ty, _, _) => {
                self.collect_type(ty, container_id);
            }
            syntax::ExprSyntax::StructValue(ty, fields, _) => {
                self.collect_type(ty, container_id);
                for field in fields {
                    self.collect_expr(&field.value, container_id);
                }
            }
            syntax::ExprSyntax::ArrayValue(values, _) => {
                for value in values {
                    self.collect_expr(value, container_id);
                }
            }
            syntax::ExprSyntax::Call(callee, args, _) => {
                for arg in args {
                    self.collect_expr(arg, container_id);
                }
                if let Some(callee) = lower_comptime_callee(callee)
                    && super::resolve_comptime_proc(
                        self.ctx.module_envs,
                        &self.ctx.current_declared.module_key,
                        container_id,
                        &callee,
                    )
                    .is_some_and(|target| target.proc_head.return_type == Type::Type)
                {
                    super::collect_comptime_call(
                        &callee,
                        container_id,
                        args,
                        syntax_expr_span(expr),
                        self.ctx,
                    );
                }
            }
            syntax::ExprSyntax::TagValue(callee, value, _) => {
                self.collect_expr(callee, container_id);
                if let Some(value) = value {
                    self.collect_expr(value, container_id);
                }
            }
            syntax::ExprSyntax::Index(base, index, _) => {
                self.collect_expr(base, container_id);
                self.collect_expr(index, container_id);
            }
            syntax::ExprSyntax::SliceRange {
                base, start, end, ..
            } => {
                self.collect_expr(base, container_id);
                self.collect_expr(start, container_id);
                if let Some(end) = end {
                    self.collect_expr(end, container_id);
                }
            }
            syntax::ExprSyntax::Try(inner, _)
            | syntax::ExprSyntax::AddressOf(inner, _)
            | syntax::ExprSyntax::Deref(inner, _)
            | syntax::ExprSyntax::Field(inner, _) => self.collect_expr(inner, container_id),
            syntax::ExprSyntax::OrElse(inner, fallback, _) => {
                self.collect_expr(inner, container_id);
                self.collect_expr(fallback, container_id);
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding: _,
                block,
                ..
            } => {
                self.collect_expr(expr, container_id);
                self.collect_block(block, container_id);
            }
            syntax::ExprSyntax::Neg(inner, _) | syntax::ExprSyntax::Not(inner, _) => {
                self.collect_expr(inner, container_id);
            }
            syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
                self.collect_expr(lhs, container_id);
                self.collect_expr(rhs, container_id);
            }
            syntax::ExprSyntax::Int(_, _)
            | syntax::ExprSyntax::Float(_, _)
            | syntax::ExprSyntax::Bool(_, _)
            | syntax::ExprSyntax::String(_, _)
            | syntax::ExprSyntax::Name(_)
            | syntax::ExprSyntax::InferredMember(_)
            | syntax::ExprSyntax::Builtin(_) => {}
        }
    }
}
