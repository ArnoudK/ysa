use super::{
    ContainerId, DeclHead, DeclTable, Expr, ExprKind, ForSource, ModuleKey, ModuleRegistry, Place,
    ProcDecl, Stmt, Type, current_module_key, resolve_type_in_scope_with_module,
};
use crate::sema_visit::{self, SemaFolder};

pub(super) fn normalize_proc_body_types(
    proc: &mut ProcDecl,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    let local_module = current_module_key(heads);
    normalize_proc_body_types_with_module(proc, heads, decl_table, &local_module, module_registry);
}

fn normalize_proc_body_types_with_module(
    proc: &mut ProcDecl,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) {
    normalize_proc_body_types_with_context(
        proc,
        proc.container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    );
}

pub(super) fn normalize_proc_body_types_with_context(
    proc: &mut ProcDecl,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) {
    for param in &mut proc.params {
        resolve_type_in_scope_with_module(
            &mut param.binding.ty,
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        );
    }
    resolve_type_in_scope_with_module(
        &mut proc.return_type,
        container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    );
    TypeNormalizer {
        container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    }
    .fold_block(&mut proc.body);
}

struct TypeNormalizer<'a> {
    container_id: ContainerId,
    heads: &'a [DeclHead],
    decl_table: &'a DeclTable,
    local_module: &'a ModuleKey,
    module_registry: &'a ModuleRegistry,
}

impl TypeNormalizer<'_> {
    fn normalize_type(&self, ty: &mut Type) {
        resolve_type_in_scope_with_module(
            ty,
            self.container_id,
            self.heads,
            self.decl_table,
            self.local_module,
            self.module_registry,
        );
    }
}

impl SemaFolder for TypeNormalizer<'_> {
    fn fold_stmt(&mut self, statement: &mut Stmt) {
        match statement {
            Stmt::Bind { binding, .. } => self.normalize_type(&mut binding.ty),
            Stmt::For(for_stmt) => match &mut for_stmt.source {
                ForSource::Slice { element_ty, .. } => self.normalize_type(element_ty),
                ForSource::Range { ty, .. } => self.normalize_type(ty),
            },
            _ => {}
        }
        sema_visit::walk_stmt_mut(self, statement);
    }

    fn fold_place(&mut self, place: &mut Place) {
        self.normalize_type(&mut place.ty);
        sema_visit::walk_place_mut(self, place);
    }

    fn fold_expr(&mut self, expr: &mut Expr) {
        self.normalize_type(&mut expr.ty);
        match &mut expr.kind {
            ExprKind::StructTypeLiteral(fields) => {
                for field in fields {
                    self.normalize_type(&mut field.ty);
                }
            }
            ExprKind::Catch { binding, .. } => {
                if let Some(binding) = binding.as_mut() {
                    self.normalize_type(&mut binding.ty);
                }
            }
            _ => {}
        }
        sema_visit::walk_expr_mut(self, expr);
    }
}
