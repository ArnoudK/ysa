use super::patterns::lookup_field_decl;
use super::*;

pub(crate) fn syntax_expr_span(expr: &syntax::ExprSyntax) -> Span {
    match expr {
        syntax::ExprSyntax::Int(_, span)
        | syntax::ExprSyntax::Float(_, span)
        | syntax::ExprSyntax::Bool(_, span)
        | syntax::ExprSyntax::String(_, span)
        | syntax::ExprSyntax::ArrayValue(_, span)
        | syntax::ExprSyntax::StructType(_, span)
        | syntax::ExprSyntax::StructValue(_, _, span)
        | syntax::ExprSyntax::AddressOf(_, span)
        | syntax::ExprSyntax::Deref(_, span)
        | syntax::ExprSyntax::TagValue(_, _, span)
        | syntax::ExprSyntax::Index(_, _, span)
        | syntax::ExprSyntax::SliceRange { span, .. }
        | syntax::ExprSyntax::Not(_, span)
        | syntax::ExprSyntax::Try(_, span)
        | syntax::ExprSyntax::OrElse(_, _, span)
        | syntax::ExprSyntax::Catch { span, .. }
        | syntax::ExprSyntax::Neg(_, span)
        | syntax::ExprSyntax::Binary(_, _, _, span) => *span,
        syntax::ExprSyntax::Type(ty) => match ty {
            syntax::TypeSyntax::Builtin { span, .. }
            | syntax::TypeSyntax::Named { span, .. }
            | syntax::TypeSyntax::Path { span, .. }
            | syntax::TypeSyntax::Call { span, .. }
            | syntax::TypeSyntax::BuiltinCall { span, .. }
            | syntax::TypeSyntax::Slice { span, .. }
            | syntax::TypeSyntax::UnknownArray { span, .. }
            | syntax::TypeSyntax::FixedArray { span, .. }
            | syntax::TypeSyntax::Option { span, .. }
            | syntax::TypeSyntax::ErrorUnion { span, .. }
            | syntax::TypeSyntax::Pointer { span, .. }
            | syntax::TypeSyntax::Proc { span, .. } => *span,
        },
        syntax::ExprSyntax::Name(name) | syntax::ExprSyntax::InferredMember(name) => name.span,
        syntax::ExprSyntax::Builtin(name) => name.span,
        syntax::ExprSyntax::Field(_, field) => field.span,
        syntax::ExprSyntax::Call(callee, args) => args
            .last()
            .map(syntax_expr_span)
            .unwrap_or_else(|| syntax_expr_span(callee)),
    }
}

pub(crate) fn expr_place_is_mutable(
    expr: &Expr,
    struct_table: &StructTable,
    env: &ScopeStack,
) -> bool {
    match &expr.kind {
        ExprKind::Name(name) => env
            .get(name)
            .map(|binding| binding.mutable)
            .unwrap_or(false),
        ExprKind::Deref(base) => match &base.ty {
            Type::Pointer { mutable, .. } => *mutable,
            _ => false,
        },
        ExprKind::Field(base, field) => {
            expr_place_is_mutable(base, struct_table, env)
                && lookup_field_decl(&base.ty, field, struct_table).is_some()
        }
        ExprKind::SliceIndex(base, _) => {
            matches!(
                base.ty,
                Type::Slice { .. } | Type::UnknownArray { .. } | Type::FixedArray { .. }
            ) && expr_is_place(base)
        }
        _ => false,
    }
}

pub(crate) fn expr_is_place(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) => true,
        ExprKind::Deref(base) => matches!(base.ty, Type::Pointer { .. } | Type::Unknown),
        ExprKind::Field(base, _) => expr_is_place(base),
        ExprKind::SliceIndex(base, _) => expr_is_place(base),
        _ => false,
    }
}

impl ScopeStack {
    pub(crate) fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
        }
    }

    pub(crate) fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub(crate) fn pop_scope(&mut self) {
        assert!(self.scopes.len() > 1, "cannot pop root scope");
        self.scopes.pop();
    }

    pub(crate) fn insert(&mut self, name: String, binding: BindingInfo) {
        self.scopes
            .last_mut()
            .expect("scope stack must have a current scope")
            .insert(name, binding);
    }

    pub(crate) fn get(&self, name: &str) -> Option<&BindingInfo> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }
}
