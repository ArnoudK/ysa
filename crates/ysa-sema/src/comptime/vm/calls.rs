//! Procedure calls shared by compile-time value and type evaluation.

use super::{GeneratedStructLiteral, VmExit, VmResult};
use crate::comptime::{
    ComptimeCall, ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, Span, VmEffect,
    call_provenance, comptime_arg_display_in_frame, comptime_instantiation_display,
    origin_comptime_type_path, resolve_comptime_proc, type_syntax_from_comptime_expr_in_frame,
    type_syntax_from_comptime_value,
};

impl ComptimeVm<'_, '_> {
    pub(super) fn eval_comptime_proc_call(
        &mut self,
        callee: &[String],
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let target = resolve_comptime_proc(
            self.module_envs,
            &frame.scope_module,
            frame.scope_container_id,
            callee,
        )
        .ok_or_else(|| {
            self.failure(
                &frame.scope_module,
                span,
                format!("unknown compile-time procedure `{}`", callee.join(".")),
            )
        })?;
        let call_args = args
            .iter()
            .map(|arg| self.eval_expr(arg, frame, effects))
            .collect::<VmResult<Vec<_>>>()?;
        let arg_displays = args
            .iter()
            .zip(&call_args)
            .map(|(arg, value)| comptime_arg_display_in_frame(arg, value, frame))
            .collect();
        let arg_type_syntaxes = args
            .iter()
            .zip(&call_args)
            .map(|(arg, value)| {
                type_syntax_from_comptime_value(value)
                    .or_else(|| type_syntax_from_comptime_expr_in_frame(arg, frame))
            })
            .collect();
        let Some(arg_keys) = crate::comptime::identity::argument_keys(&call_args) else {
            self.diagnostics.push(crate::Diagnostic::compile_error(
                "compile-time argument has no evaluated value identity",
                Some(span),
            ));
            return Err(VmExit::Abort);
        };
        let call = ComptimeCall {
            declared: target.declared,
            proc_syntax: target.proc_syntax,
            proc_head: target.proc_head,
            lowered_body: &target.lowered_body,
            caller_module_key: frame.scope_module.clone(),
            args: call_args,
            arg_keys,
            arg_type_syntaxes,
            arg_displays,
            call_span: span,
        };
        let mut result = self.execute_call(&call).ok_or(VmExit::Abort)?;
        effects.append(&mut result.effects);
        let ComptimeValue::StructLiteral {
            fields,
            items,
            span,
        } = result.value
        else {
            return Ok(result.value);
        };
        self.instantiate_struct_literal(
            GeneratedStructLiteral {
                display: comptime_instantiation_display(call.proc_head, &call.arg_displays),
                fields,
                items,
                span,
                canonical_path: crate::comptime::support::public_comptime_type_path(&call),
                identity: origin_comptime_type_path(&call),
                provenance: call_provenance(&call),
            },
            frame,
            effects,
        )
        .ok_or(VmExit::Abort)
    }
}
