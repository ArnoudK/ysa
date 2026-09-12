use ysa_syntax as syntax;

/// Public syntax visitor traversal contract.
pub trait SyntaxVisitor<'a> {
    /// Visits or transforms the `visit_module` semantic component.
    fn visit_module(&mut self, module: &'a syntax::ModuleSyntax) {
        walk_module(self, module);
    }

    /// Visits or transforms the `visit_item` semantic component.
    fn visit_item(&mut self, item: &'a syntax::ItemSyntax) {
        walk_item(self, item);
    }

    /// Visits or transforms the `visit_struct_member` semantic component.
    fn visit_struct_member(&mut self, member: &'a syntax::StructMemberSyntax) {
        walk_struct_member(self, member);
    }

    /// Visits or transforms the `visit_proc` semantic component.
    fn visit_proc(&mut self, proc: &'a syntax::ProcSyntax) {
        walk_proc(self, proc);
    }

    /// Visits or transforms the `visit_const` semantic component.
    fn visit_const(&mut self, item: &'a syntax::ConstSyntax) {
        walk_const(self, item);
    }

    /// Visits or transforms the `visit_stmt` semantic component.
    fn visit_stmt(&mut self, statement: &'a syntax::StmtSyntax) {
        walk_stmt(self, statement);
    }

    /// Visits or transforms the `visit_expr` semantic component.
    fn visit_expr(&mut self, expr: &'a syntax::ExprSyntax) {
        walk_expr(self, expr);
    }
}

/// Public walk module semantic operation.
pub fn walk_module<'a, V>(visitor: &mut V, module: &'a syntax::ModuleSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    for item in &module.items {
        visitor.visit_item(item);
    }
}

/// Public walk item semantic operation.
pub fn walk_item<'a, V>(visitor: &mut V, item: &'a syntax::ItemSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    match item {
        syntax::ItemSyntax::Public { item, .. } => visitor.visit_item(item),
        syntax::ItemSyntax::Test(item) => walk_block(visitor, &item.body),
        syntax::ItemSyntax::Struct(item) => {
            for member in &item.members {
                visitor.visit_struct_member(member);
            }
        }
        syntax::ItemSyntax::Const(item) => visitor.visit_const(item),
        syntax::ItemSyntax::Proc(proc) => visitor.visit_proc(proc),
        syntax::ItemSyntax::Directive(item) => visitor.visit_expr(&item.expr),
        syntax::ItemSyntax::Tag(_)
        | syntax::ItemSyntax::Flags(_)
        | syntax::ItemSyntax::Error(_)
        | syntax::ItemSyntax::Protocol(_)
        | syntax::ItemSyntax::Opaque(_)
        | syntax::ItemSyntax::Union(_) => {}
    }
}

/// Public walk struct member semantic operation.
pub fn walk_struct_member<'a, V>(visitor: &mut V, member: &'a syntax::StructMemberSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    if let syntax::StructMemberSyntax::Item(item) = member {
        visitor.visit_item(item);
    }
}

/// Public walk proc semantic operation.
pub fn walk_proc<'a, V>(visitor: &mut V, proc: &'a syntax::ProcSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    walk_block(visitor, &proc.body);
}

/// Public walk const semantic operation.
pub fn walk_const<'a, V>(visitor: &mut V, item: &'a syntax::ConstSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    visitor.visit_expr(&item.value);
}

/// Public walk block semantic operation.
pub fn walk_block<'a, V>(visitor: &mut V, block: &'a syntax::BlockSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    for statement in &block.statements {
        visitor.visit_stmt(statement);
    }
}

/// Public walk stmt semantic operation.
pub fn walk_stmt<'a, V>(visitor: &mut V, statement: &'a syntax::StmtSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    match statement {
        syntax::StmtSyntax::Asm(asm) => {
            for operand in &asm.operands {
                visitor.visit_expr(&operand.value);
            }
        }
        syntax::StmtSyntax::Binding(binding) => visitor.visit_expr(&binding.value),
        syntax::StmtSyntax::Assign(assign) => {
            walk_place(visitor, &assign.target);
            visitor.visit_expr(&assign.value);
        }
        syntax::StmtSyntax::Match(match_stmt) => {
            visitor.visit_expr(&match_stmt.value);
            for arm in &match_stmt.arms {
                walk_block(visitor, &arm.block);
            }
        }
        syntax::StmtSyntax::For(for_stmt) => {
            match &for_stmt.source {
                syntax::ForSourceSyntax::Expr(expr) => visitor.visit_expr(expr),
                syntax::ForSourceSyntax::Range { start, end, .. } => {
                    visitor.visit_expr(start);
                    visitor.visit_expr(end);
                }
            }
            walk_block(visitor, &for_stmt.body);
        }
        syntax::StmtSyntax::While(while_stmt) => {
            visitor.visit_expr(&while_stmt.condition);
            walk_block(visitor, &while_stmt.body);
        }
        syntax::StmtSyntax::Defer { block, .. } => walk_block(visitor, block),
        syntax::StmtSyntax::Give(expr)
        | syntax::StmtSyntax::Return {
            value: Some(expr), ..
        }
        | syntax::StmtSyntax::Discard { value: expr, .. }
        | syntax::StmtSyntax::Expr(expr) => visitor.visit_expr(expr),
        syntax::StmtSyntax::Return { value: None, .. }
        | syntax::StmtSyntax::Break { .. }
        | syntax::StmtSyntax::Continue { .. } => {}
    }
}

/// Public walk place semantic operation.
pub fn walk_place<'a, V>(visitor: &mut V, place: &'a syntax::PlaceSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    for projection in &place.projections {
        if let syntax::PlaceProjectionSyntax::Index(index, _) = projection {
            visitor.visit_expr(index);
        }
    }
}

/// Public walk expr semantic operation.
pub fn walk_expr<'a, V>(visitor: &mut V, expr: &'a syntax::ExprSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    match expr {
        syntax::ExprSyntax::ArrayValue(values, _) => {
            for value in values {
                visitor.visit_expr(value);
            }
        }
        syntax::ExprSyntax::StructType(members, _) => {
            for member in members {
                visitor.visit_struct_member(member);
            }
        }
        syntax::ExprSyntax::StructValue(_, fields, _) => {
            for field in fields {
                visitor.visit_expr(&field.value);
            }
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Not(inner, _)
        | syntax::ExprSyntax::Try(inner, _)
        | syntax::ExprSyntax::Neg(inner, _) => visitor.visit_expr(inner),
        syntax::ExprSyntax::Field(base, _) => visitor.visit_expr(base),
        syntax::ExprSyntax::Index(base, index, _) => {
            visitor.visit_expr(base);
            visitor.visit_expr(index);
        }
        syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => {
            visitor.visit_expr(base);
            visitor.visit_expr(start);
            if let Some(end) = end {
                visitor.visit_expr(end);
            }
        }
        syntax::ExprSyntax::TagValue(callee, value, _) => {
            visitor.visit_expr(callee);
            if let Some(value) = value {
                visitor.visit_expr(value);
            }
        }
        syntax::ExprSyntax::Call(callee, args, _) => {
            visitor.visit_expr(callee);
            for arg in args {
                visitor.visit_expr(arg);
            }
        }
        syntax::ExprSyntax::OrElse(lhs, rhs, _) | syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
            visitor.visit_expr(lhs);
            visitor.visit_expr(rhs);
        }
        syntax::ExprSyntax::Catch { expr, block, .. } => {
            visitor.visit_expr(expr);
            walk_block(visitor, block);
        }
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::Type(_)
        | syntax::ExprSyntax::Name(_)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::FlagsValue(_, _, _) => {}
    }
}
