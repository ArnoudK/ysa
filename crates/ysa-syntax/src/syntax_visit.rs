//! Shared traversal of source syntax, including expressions embedded in types.

use crate as syntax;

/// Visits original syntax without changing the tree.
pub trait SyntaxVisitor<'a> {
    /// Visits a module's declarations.
    fn visit_module(&mut self, module: &'a syntax::ModuleSyntax) {
        walk_module(self, module);
    }

    /// Visits one declaration.
    fn visit_item(&mut self, item: &'a syntax::ItemSyntax) {
        walk_item(self, item);
    }

    /// Visits a field or nested declaration.
    fn visit_struct_member(&mut self, member: &'a syntax::StructMemberSyntax) {
        walk_struct_member(self, member);
    }

    /// Visits a procedure's signature and body.
    fn visit_proc(&mut self, proc: &'a syntax::ProcSyntax) {
        walk_proc(self, proc);
    }

    /// Visits a constant's value.
    fn visit_const(&mut self, item: &'a syntax::ConstSyntax) {
        walk_const(self, item);
    }

    /// Visits a statement and its children.
    fn visit_stmt(&mut self, statement: &'a syntax::StmtSyntax) {
        walk_stmt(self, statement);
    }

    /// Visits an expression and its children.
    fn visit_expr(&mut self, expr: &'a syntax::ExprSyntax) {
        walk_expr(self, expr);
    }

    /// Visits type syntax and expressions embedded in type arguments.
    fn visit_type(&mut self, ty: &'a syntax::TypeSyntax) {
        walk_type(self, ty);
    }
}

/// Visits each item in a module.
pub fn walk_module<'a, V>(visitor: &mut V, module: &'a syntax::ModuleSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    for item in &module.items {
        visitor.visit_item(item);
    }
}

/// Visits the children of a declaration.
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
        syntax::ItemSyntax::Tag(item) => {
            if let Some(repr) = &item.repr {
                visitor.visit_type(repr);
            }
            for variant in &item.variants {
                visitor.visit_type(&variant.ty);
            }
        }
        syntax::ItemSyntax::Union(item) => {
            for field in &item.fields {
                visitor.visit_type(&field.ty);
            }
        }
        syntax::ItemSyntax::Flags(item) => visitor.visit_type(&item.backing),
        syntax::ItemSyntax::Protocol(item) => {
            for method in &item.methods {
                walk_signature(visitor, &method.params, method.return_type.as_ref());
            }
        }
        syntax::ItemSyntax::Error(_) | syntax::ItemSyntax::Opaque(_) => {}
    }
}

/// Visits a field's type or a nested declaration.
pub fn walk_struct_member<'a, V>(visitor: &mut V, member: &'a syntax::StructMemberSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    match member {
        syntax::StructMemberSyntax::Item(item) => visitor.visit_item(item),
        syntax::StructMemberSyntax::Field(field) => visitor.visit_type(&field.ty),
    }
}

/// Visits a procedure's parameter types, return type, and body.
pub fn walk_proc<'a, V>(visitor: &mut V, proc: &'a syntax::ProcSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    walk_signature(visitor, &proc.params, proc.return_type.as_ref());
    walk_block(visitor, &proc.body);
}

/// Visits a constant's declared type, then its value expression.
pub fn walk_const<'a, V>(visitor: &mut V, item: &'a syntax::ConstSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    if let Some(ty) = &item.ty {
        visitor.visit_type(ty);
    }
    visitor.visit_expr(&item.value);
}

/// Visits each statement in a block.
pub fn walk_block<'a, V>(visitor: &mut V, block: &'a syntax::BlockSyntax)
where
    V: SyntaxVisitor<'a> + ?Sized,
{
    for statement in &block.statements {
        visitor.visit_stmt(statement);
    }
}

/// Visits a statement's expressions, types, and nested blocks.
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
        syntax::StmtSyntax::Binding(binding) => {
            if let Some(ty) = &binding.ty {
                visitor.visit_type(ty);
            }
            visitor.visit_expr(&binding.value);
        }
        syntax::StmtSyntax::Assign(assign) => {
            walk_place(visitor, &assign.target);
            visitor.visit_expr(&assign.value);
        }
        syntax::StmtSyntax::Match(match_stmt) => {
            visitor.visit_expr(&match_stmt.value);
            for arm in &match_stmt.arms {
                if let Some(guard) = &arm.guard {
                    visitor.visit_expr(guard);
                }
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
        syntax::StmtSyntax::Give {
            value: Some(expr), ..
        }
        | syntax::StmtSyntax::Return {
            value: Some(expr), ..
        }
        | syntax::StmtSyntax::Discard { value: expr, .. }
        | syntax::StmtSyntax::Expr(expr) => visitor.visit_expr(expr),
        syntax::StmtSyntax::Give { value: None, .. }
        | syntax::StmtSyntax::Return { value: None, .. }
        | syntax::StmtSyntax::Break { .. }
        | syntax::StmtSyntax::Continue { .. } => {}
    }
}

/// Visits index expressions within an assignment target.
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

/// Visits an expression's children, including embedded declarations and types.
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
        syntax::ExprSyntax::StructValue(ty, fields, _) => {
            visitor.visit_type(ty);
            for field in fields {
                visitor.visit_expr(&field.value);
            }
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Not(inner, _)
        | syntax::ExprSyntax::Try(inner, _)
        | syntax::ExprSyntax::Neg(inner, _)
        | syntax::ExprSyntax::Group(inner, _) => visitor.visit_expr(inner),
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
        syntax::ExprSyntax::OrElse(lhs, rhs, _)
        | syntax::ExprSyntax::Binary(lhs, _, rhs, _)
        | syntax::ExprSyntax::Logical(lhs, _, rhs, _) => {
            visitor.visit_expr(lhs);
            visitor.visit_expr(rhs);
        }
        syntax::ExprSyntax::Catch { expr, block, .. } => {
            visitor.visit_expr(expr);
            walk_block(visitor, block);
        }
        syntax::ExprSyntax::Type(ty) | syntax::ExprSyntax::FlagsValue(ty, _, _) => {
            visitor.visit_type(ty);
        }
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::Name(_)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::Invalid(_) => {}
    }
}

/// Walks type arguments and nested type annotations.
pub fn walk_type<'a, V: SyntaxVisitor<'a> + ?Sized>(visitor: &mut V, ty: &'a syntax::TypeSyntax) {
    use syntax::TypeSyntax;
    match ty {
        TypeSyntax::Call { args, .. } | TypeSyntax::BuiltinCall { args, .. } => {
            for arg in args {
                visitor.visit_expr(arg);
            }
        }
        TypeSyntax::Slice { element, .. }
        | TypeSyntax::UnknownArray { element, .. }
        | TypeSyntax::Pointer {
            pointee: element, ..
        }
        | TypeSyntax::FixedArray { element, .. }
        | TypeSyntax::Option { inner: element, .. } => {
            visitor.visit_type(element);
        }
        TypeSyntax::ErrorUnion { error, payload, .. } => {
            visitor.visit_type(error);
            visitor.visit_type(payload);
        }
        TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => walk_signature(visitor, params, return_type.as_deref()),
        TypeSyntax::Resolved { .. }
        | TypeSyntax::Invalid { .. }
        | TypeSyntax::Builtin { .. }
        | TypeSyntax::Named { .. }
        | TypeSyntax::Path { .. } => {}
    }
}

fn walk_signature<'a, V: SyntaxVisitor<'a> + ?Sized>(
    visitor: &mut V,
    params: &'a [syntax::ParamSyntax],
    return_type: Option<&'a syntax::TypeSyntax>,
) {
    for param in params {
        visitor.visit_type(&param.ty);
    }
    if let Some(ty) = return_type {
        visitor.visit_type(ty);
    }
}
