//! Evaluate constants in their declaring scope through the ordinary comptime VM.

use super::{VmExit, VmResult};
use crate::comptime::{
    ComptimeFrame, ComptimeValue, ComptimeVm, Diagnostic, Span, VmEffect,
    comptime_value_from_semantic_value, lower_comptime_expr,
};
use crate::{DeclInfo, Type};
use std::collections::HashMap;

impl ComptimeVm<'_, '_> {
    pub(super) fn resolve_decl_value(
        &mut self,
        member: &DeclInfo,
        span: Span,
        caller: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        if let Some(value) = member
            .const_value
            .as_ref()
            .and_then(comptime_value_from_semantic_value)
        {
            return Ok(value);
        }
        if let Type::Aggregate(aggregate) = &member.ty {
            return Ok(ComptimeValue::Type(Type::Aggregate(aggregate.clone())));
        }

        let envs = self.module_envs;
        let module = &member.canonical_path.module;
        let syntax = envs
            .get(module)
            .ok_or_else(|| {
                self.failure(
                    &caller.scope_module,
                    span,
                    "compiler could not find the constant's declaring module",
                )
            })?
            .const_defs
            .get(&member.decl_id)
            .ok_or_else(|| {
                self.failure(
                    &caller.scope_module,
                    span,
                    format!("`{}` has no compile-time constant value", member.name),
                )
            })?;
        if self
            .const_stack
            .iter()
            .any(|(owner, id)| owner == module && *id == member.decl_id)
        {
            self.diagnostics.push(
                Diagnostic::compile_error(
                    format!("cyclic compile-time constant `{}`", member.name),
                    Some(span),
                )
                .with_source_path(caller.scope_module.display()),
            );
            return Err(VmExit::Abort);
        }
        let Some(expr) = lower_comptime_expr(&syntax.value) else {
            self.diagnostics.push(
                Diagnostic::compile_error(
                    format!(
                        "constant `{}` uses an unsupported compile-time expression",
                        member.name
                    ),
                    Some(syntax.name_span),
                )
                .with_source_path(module.display()),
            );
            return Err(VmExit::Abort);
        };
        let mut frame = ComptimeFrame {
            proc_head: caller.proc_head.clone(),
            scope_module: module.clone(),
            scope_container_id: member.owner_container_id,
            locals: HashMap::new(),
            local_type_syntaxes: HashMap::new(),
            give_type: None,
            loop_path: Vec::new(),
            arg_displays: caller.arg_displays.clone(),
            arg_keys: caller.arg_keys.clone(),
            call_span: syntax.name_span,
        };
        frame.proc_head.return_type = Type::Unit;
        self.const_stack.push((module.clone(), member.decl_id));
        let captures = self.assertion_captures.take();
        let result = self.eval_expr(&expr, &mut frame, effects);
        self.assertion_captures = captures;
        self.const_stack.pop();
        match result {
            Err(
                VmExit::Return(_)
                | VmExit::Give(_)
                | VmExit::Break { .. }
                | VmExit::Continue { .. },
            ) => {
                self.diagnostics.push(
                    Diagnostic::compile_error(
                        "compile-time constant cannot transfer control to its caller",
                        Some(crate::typecheck::syntax_expr_span(&syntax.value)),
                    )
                    .with_source_path(module.display()),
                );
                Err(VmExit::Abort)
            }
            result => result,
        }
    }
}
