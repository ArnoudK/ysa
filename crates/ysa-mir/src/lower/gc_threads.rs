//! MIR lowering for GC-owned native thread creation.

use ysa_sema::Expr;

use crate::{BasicBlockId, Constant, Rvalue, SourceInfo};

use super::{
    MirLowerError,
    state::{FunctionLowerer, LocalIds, proc_ref_constant_from_expr},
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_gc_join(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let [gc, handle] = args else {
            return Err(self.error(
                Some(expr.span),
                "validated gc.join call does not have a receiver and handle",
            ));
        };
        Ok(Rvalue::GcJoin {
            source: SourceInfo { span: expr.span },
            gc: self.lower_expr_operand(gc, current, local_ids)?,
            handle: self.lower_expr_operand(handle, current, local_ids)?,
        })
    }

    pub(super) fn lower_gc_spawn(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let [gc, start, arg, out] = args else {
            return Err(self.error(
                Some(expr.span),
                "validated gc.spawn call does not have a receiver and three arguments",
            ));
        };
        let Some(Constant::ProcRef { function, .. }) =
            proc_ref_constant_from_expr(start, self.function_ids)
        else {
            return Err(self.error(
                Some(start.span),
                "validated gc.spawn entry does not resolve to a function identity",
            ));
        };
        Ok(Rvalue::GcSpawn {
            source: SourceInfo { span: expr.span },
            gc: self.lower_expr_operand(gc, current, local_ids)?,
            function,
            arg: self.lower_expr_operand(arg, current, local_ids)?,
            out: self.lower_expr_operand(out, current, local_ids)?,
        })
    }
}
