use ysa_sema::sema_visit::{SemaVisitor, walk_expr, walk_stmt};

use super::{AllocatorKind, Block, Expr, ExprKind, FunctionIds, RuntimeProc, Stmt};

pub(super) fn collect_gc_enabled_procs(
    procs: &[RuntimeProc<'_>],
    function_ids: &FunctionIds,
) -> Vec<bool> {
    let mut gc_enabled = procs
        .iter()
        .map(|proc| proc_uses_gc_directly(proc.proc))
        .collect::<Vec<_>>();

    let mut changed = true;
    while changed {
        changed = false;
        for (index, proc) in procs.iter().enumerate() {
            if gc_enabled[index] {
                continue;
            }
            if block_calls_gc_enabled(&proc.proc.body, function_ids, &gc_enabled) {
                gc_enabled[index] = true;
                changed = true;
            }
        }
    }

    gc_enabled
}

fn proc_uses_gc_directly(proc: &ysa_sema::ProcDecl) -> bool {
    proc.params
        .iter()
        .any(|param| param.binding.ty.uses_gc_managed_refs())
        || proc.return_type.uses_gc_managed_refs()
        || block_uses_gc_directly(&proc.body)
}

fn block_uses_gc_directly(block: &Block) -> bool {
    block_has_expr(block, |expr| {
        expr.ty.uses_gc_managed_refs()
            || matches!(&expr.kind, ExprKind::Call(callee, args)
                if builtin_call_uses_gc_directly(callee, args))
    })
}

fn block_calls_gc_enabled(block: &Block, function_ids: &FunctionIds, gc_enabled: &[bool]) -> bool {
    block_has_expr(block, |expr| {
        let ExprKind::Call(callee, _) = &expr.kind else {
            return false;
        };
        callee
            .resolved_to
            .as_deref()
            .and_then(|resolved| function_ids.get_resolved(resolved))
            .is_some_and(|id| gc_enabled.get(id.0 as usize).copied().unwrap_or(false))
    })
}

fn block_has_expr(block: &Block, predicate: impl FnMut(&Expr) -> bool) -> bool {
    let mut search = ExprSearch {
        predicate,
        found: false,
    };
    search.visit_block(block);
    search.found
}

struct ExprSearch<F> {
    predicate: F,
    found: bool,
}

impl<'a, F: FnMut(&Expr) -> bool> SemaVisitor<'a> for ExprSearch<F> {
    fn visit_block(&mut self, block: &'a Block) {
        for statement in &block.statements {
            if self.found {
                break;
            }
            self.visit_stmt(statement);
        }
    }

    fn visit_stmt(&mut self, statement: &'a Stmt) {
        // Assembly operands are scalar plain data and cannot reference the collector.
        if !self.found && !matches!(statement, Stmt::Asm(_)) {
            walk_stmt(self, statement);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found {
            return;
        }
        self.found = (self.predicate)(expr);
        if !self.found {
            walk_expr(self, expr);
        }
    }
}

fn builtin_call_uses_gc_directly(callee: &Expr, args: &[Expr]) -> bool {
    let ExprKind::Builtin(kind) = &callee.kind else {
        return false;
    };
    match kind {
        ysa_syntax::BuiltinKind::WithGc
        | ysa_syntax::BuiltinKind::CreateGc
        | ysa_syntax::BuiltinKind::GcAllocator
        | ysa_syntax::BuiltinKind::GcCollect
        | ysa_syntax::BuiltinKind::GcSpawn
        | ysa_syntax::BuiltinKind::GcJoin => true,
        ysa_syntax::BuiltinKind::AllocatorCreate
        | ysa_syntax::BuiltinKind::AllocatorAlloc
        | ysa_syntax::BuiltinKind::AllocatorRealloc => args
            .first()
            .and_then(|allocator| allocator.const_value.as_ref())
            .is_some_and(|value| matches!(value, ysa_sema::Value::Allocator(AllocatorKind::Gc))),
        _ => false,
    }
}
