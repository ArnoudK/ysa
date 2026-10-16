//! Links the collector for GC procedures and platform shims for native Windows calls.

use ysa_mir::{CallTarget, MirModule, Rvalue, Statement};

pub(crate) fn module_uses_alloc_runtime(module: &MirModule) -> bool {
    module.uses_gc() || module.functions.iter().any(|function| {
        function.blocks.iter().any(|block| block.statements.iter().any(|statement| {
            let (Statement::Assign { value, .. } | Statement::Eval { value, .. }) = statement else { return false };
            matches!(value, Rvalue::Call { callee: CallTarget::Extern { symbol, .. }, .. } if symbol.starts_with("ysa_windows_"))
        }))
    })
}

pub(crate) fn module_uses_gc_runtime(module: &MirModule) -> bool {
    module.uses_gc()
}
