use crate::{Block, Expr, ExprKind, ForSource, Place, PlaceProjection, Stmt};

/// Public sema visitor traversal contract.
pub trait SemaVisitor<'a> {
    /// Visits or transforms the `visit_block` semantic component.
    fn visit_block(&mut self, block: &'a Block) {
        walk_block(self, block);
    }

    /// Visits or transforms the `visit_stmt` semantic component.
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        walk_stmt(self, statement);
    }

    /// Visits expressions in a place, including assignment indices.
    fn visit_place(&mut self, place: &'a Place) {
        walk_place(self, place);
    }

    /// Visits or transforms the `visit_expr` semantic component.
    fn visit_expr(&mut self, expr: &'a Expr) {
        walk_expr(self, expr);
    }
}

/// Public walk block semantic operation.
pub fn walk_block<'a, V>(visitor: &mut V, block: &'a Block)
where
    V: SemaVisitor<'a> + ?Sized,
{
    for statement in &block.statements {
        visitor.visit_stmt(statement);
    }
}

/// Public walk stmt semantic operation.
pub fn walk_stmt<'a, V>(visitor: &mut V, statement: &'a Stmt)
where
    V: SemaVisitor<'a> + ?Sized,
{
    match statement {
        Stmt::Asm(asm) => {
            for operand in &asm.operands {
                visitor.visit_expr(&operand.value);
            }
        }
        Stmt::Bind { value, .. } => visitor.visit_expr(value),
        Stmt::Assign { target, value, .. } => {
            visitor.visit_place(target);
            visitor.visit_expr(value);
        }
        Stmt::Match { value, arms, .. } => {
            visitor.visit_expr(value);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    visitor.visit_expr(guard);
                }
                visitor.visit_block(&arm.block);
            }
        }
        Stmt::For(statement) => {
            match &statement.source {
                ForSource::Slice { value, .. } => visitor.visit_expr(value),
                ForSource::Range { start, end, .. } => {
                    visitor.visit_expr(start);
                    visitor.visit_expr(end);
                }
            }
            visitor.visit_block(&statement.body);
        }
        Stmt::While(statement) => {
            visitor.visit_expr(&statement.condition);
            visitor.visit_block(&statement.body);
        }
        Stmt::Defer { block, .. } => visitor.visit_block(block),
        Stmt::Give { value, .. } | Stmt::Return { value, .. } => {
            if let Some(value) = value {
                visitor.visit_expr(value);
            }
        }
        Stmt::Discard(value) | Stmt::Expr(value) => {
            visitor.visit_expr(value);
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

/// Visits expressions used to calculate a place's index projections.
pub fn walk_place<'a, V>(visitor: &mut V, place: &'a Place)
where
    V: SemaVisitor<'a> + ?Sized,
{
    for projection in &place.projections {
        if let PlaceProjection::Index(index) = projection {
            visitor.visit_expr(index);
        }
    }
}

/// Public walk expr semantic operation.
pub fn walk_expr<'a, V>(visitor: &mut V, expr: &'a Expr)
where
    V: SemaVisitor<'a> + ?Sized,
{
    match &expr.kind {
        ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                visitor.visit_expr(&field.value);
            }
        }
        ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                visitor.visit_expr(value);
            }
        }
        ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                visitor.visit_expr(value);
            }
        }
        ExprKind::ProtocolObject { object, .. } | ExprKind::ProtocolMethod { object, .. } => {
            visitor.visit_expr(object);
        }
        ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::Field(inner, _) => visitor.visit_expr(inner),
        ExprKind::SliceIndex(base, index)
        | ExprKind::OrElse(base, index)
        | ExprKind::Binary(base, _, index)
        | ExprKind::Logical(base, _, index)
        | ExprKind::Compare(base, _, index) => {
            visitor.visit_expr(base);
            visitor.visit_expr(index);
        }
        ExprKind::SliceRange { base, start, end } => {
            visitor.visit_expr(base);
            visitor.visit_expr(start);
            if let Some(end) = end {
                visitor.visit_expr(end);
            }
        }
        ExprKind::Call(callee, args) => {
            visitor.visit_expr(callee);
            for arg in args {
                visitor.visit_expr(arg);
            }
        }
        ExprKind::Catch { expr, block, .. } => {
            visitor.visit_expr(expr);
            visitor.visit_block(block);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => {}
    }
}

/// Public sema folder traversal contract.
pub trait SemaFolder {
    /// Visits or transforms the `fold_block` semantic component.
    fn fold_block(&mut self, block: &mut Block) {
        walk_block_mut(self, block);
    }

    /// Visits or transforms the `fold_stmt` semantic component.
    fn fold_stmt(&mut self, statement: &mut Stmt) {
        walk_stmt_mut(self, statement);
    }

    /// Visits or transforms the `fold_place` semantic component.
    fn fold_place(&mut self, place: &mut Place) {
        walk_place_mut(self, place);
    }

    /// Visits or transforms the `fold_expr` semantic component.
    fn fold_expr(&mut self, expr: &mut Expr) {
        walk_expr_mut(self, expr);
    }
}

/// Public walk block mut semantic operation.
pub fn walk_block_mut<V>(folder: &mut V, block: &mut Block)
where
    V: SemaFolder + ?Sized,
{
    for statement in &mut block.statements {
        folder.fold_stmt(statement);
    }
}

/// Public walk stmt mut semantic operation.
pub fn walk_stmt_mut<V>(folder: &mut V, statement: &mut Stmt)
where
    V: SemaFolder + ?Sized,
{
    match statement {
        Stmt::Asm(asm) => {
            for operand in &mut asm.operands {
                folder.fold_expr(&mut operand.value);
            }
        }
        Stmt::Bind { value, .. } => folder.fold_expr(value),
        Stmt::Assign { target, value, .. } => {
            folder.fold_place(target);
            folder.fold_expr(value);
        }
        Stmt::Match { value, arms, .. } => {
            folder.fold_expr(value);
            for arm in arms {
                if let Some(guard) = &mut arm.guard {
                    folder.fold_expr(guard);
                }
                folder.fold_block(&mut arm.block);
            }
        }
        Stmt::For(statement) => {
            match &mut statement.source {
                ForSource::Slice { value, .. } => folder.fold_expr(value),
                ForSource::Range { start, end, .. } => {
                    folder.fold_expr(start);
                    folder.fold_expr(end);
                }
            }
            folder.fold_block(&mut statement.body);
        }
        Stmt::While(statement) => {
            folder.fold_expr(&mut statement.condition);
            folder.fold_block(&mut statement.body);
        }
        Stmt::Defer { block, .. } => folder.fold_block(block),
        Stmt::Discard(value) | Stmt::Expr(value) => {
            folder.fold_expr(value);
        }
        Stmt::Give { value, .. } | Stmt::Return { value, .. } => {
            if let Some(value) = value {
                folder.fold_expr(value);
            }
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

/// Public walk place mut semantic operation.
pub fn walk_place_mut<V>(folder: &mut V, place: &mut Place)
where
    V: SemaFolder + ?Sized,
{
    for projection in &mut place.projections {
        if let PlaceProjection::Index(index) = projection {
            folder.fold_expr(index);
        }
    }
}

/// Public walk expr mut semantic operation.
pub fn walk_expr_mut<V>(folder: &mut V, expr: &mut Expr)
where
    V: SemaFolder + ?Sized,
{
    match &mut expr.kind {
        ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                folder.fold_expr(&mut field.value);
            }
        }
        ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                folder.fold_expr(value);
            }
        }
        ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                folder.fold_expr(value);
            }
        }
        ExprKind::ProtocolObject { object, .. } | ExprKind::ProtocolMethod { object, .. } => {
            folder.fold_expr(object);
        }
        ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::Field(inner, _) => folder.fold_expr(inner),
        ExprKind::SliceIndex(base, index)
        | ExprKind::OrElse(base, index)
        | ExprKind::Binary(base, _, index)
        | ExprKind::Logical(base, _, index)
        | ExprKind::Compare(base, _, index) => {
            folder.fold_expr(base);
            folder.fold_expr(index);
        }
        ExprKind::SliceRange { base, start, end } => {
            folder.fold_expr(base);
            folder.fold_expr(start);
            if let Some(end) = end {
                folder.fold_expr(end);
            }
        }
        ExprKind::Call(callee, args) => {
            folder.fold_expr(callee);
            for arg in args {
                folder.fold_expr(arg);
            }
        }
        ExprKind::Catch { expr, block, .. } => {
            folder.fold_expr(expr);
            folder.fold_block(block);
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => {}
    }
}
