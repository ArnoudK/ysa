//! Error propagation and catch expressions use the same exits as statements.

use super::{VmExit, VmResult, control::commit_scope};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeStmtIr, ComptimeValue, ComptimeVm, Diagnostic, Span,
    Type, VmEffect, display_comptime_value,
};

impl ComptimeVm<'_, '_> {
    pub(super) fn eval_try(
        &mut self,
        expr: &ComptimeExprIr,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        if !matches!(frame.proc_head.return_type, Type::ErrorUnion { .. }) {
            self.diagnostics.push(
                Diagnostic::try_requires_error_union_return(Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        }
        match self.eval_expr(expr, frame, effects)? {
            ComptimeValue::ErrorUnion {
                is_error: false,
                value,
                ..
            } => Ok(*value),
            ComptimeValue::ErrorUnion {
                is_error: true,
                value,
                ..
            } => {
                let expected = frame.proc_head.return_type.clone();
                let returned =
                    self.contextualize_comptime_value(*value, &expected, frame, effects)?;
                Err(VmExit::Return(Box::new(returned)))
            }
            value => {
                self.diagnostics.push(
                    Diagnostic::try_requires_error_union(
                        display_comptime_value(&value),
                        Some(span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
        }
    }

    pub(super) fn eval_catch(
        &mut self,
        expr: &ComptimeExprIr,
        binding: Option<&str>,
        block: &[ComptimeStmtIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let (failure, payload_type) = match self.eval_expr(expr, frame, effects)? {
            ComptimeValue::ErrorUnion {
                is_error: false,
                value,
                ..
            } => return Ok(*value),
            ComptimeValue::ErrorUnion {
                is_error: true,
                value,
                ty,
            } => {
                let Type::ErrorUnion { payload, .. } = ty else {
                    return Err(VmExit::Abort);
                };
                (value, payload.as_ref().clone())
            }
            value => {
                self.diagnostics.push(
                    Diagnostic::catch_requires_error_union(
                        display_comptime_value(&value),
                        Some(span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                return Err(VmExit::Abort);
            }
        };
        let mut catch_frame = frame.clone();
        catch_frame.give_type = Some(payload_type);
        if let Some(name) = binding {
            catch_frame.locals.insert(name.to_string(), *failure);
        }
        let result = self.execute_block(block, &mut catch_frame, effects);
        commit_scope(frame, catch_frame);
        match result {
            Err(VmExit::Give(value)) => Ok(*value),
            Err(exit) => Err(exit),
            Ok(()) => {
                self.diagnostics.push(
                    Diagnostic::catch_block_must_give_or_return(Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
        }
    }
}
