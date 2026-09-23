use crate::comptime::{
    ComptimeCall, ComptimeFrame, ComptimeInstantiations, ComptimeModuleEnvs, ComptimeStmtIr,
    ComptimeValue, ComptimeVm, ComptimeVmResult, Diagnostic, InstantiationKey, ParamMode, VmEffect,
    display_comptime_value, lower_comptime_body,
};
use std::{collections::HashMap, ops::ControlFlow};

mod builtins;
mod eval;
mod generated;
mod types;
mod values;
pub(super) use generated::GeneratedStructLiteral;

fn assign_local(
    frame: &mut ComptimeFrame,
    root: &str,
    fields: &[String],
    value: ComptimeValue,
) -> Option<()> {
    let mut target = frame.locals.get_mut(root)?;
    for name in fields {
        let ComptimeValue::StructValue(members) = target else {
            return None;
        };
        target = &mut members.iter_mut().find(|(field, _)| field == name)?.1;
    }
    *target = value;
    Some(())
}

impl<'a, 'b> ComptimeVm<'a, 'b> {
    pub(in crate::comptime) fn new(
        module_envs: &'a ComptimeModuleEnvs<'a>,
        seen_instantiations: &'b mut ComptimeInstantiations,
        next_decl_id: &'b mut u32,
        next_container_id: &'b mut u32,
        diagnostics: &'b mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            assertion_captures: None,
            assertion_stack: Vec::new(),
            module_envs,
            seen_instantiations,
            next_decl_id,
            next_container_id,
            diagnostics,
        }
    }

    pub(in crate::comptime) fn execute_call(
        &mut self,
        call: &ComptimeCall<'a>,
    ) -> Option<ComptimeVmResult> {
        self.assertion_stack.push((
            call.proc_head.canonical_path.mangle(),
            call.caller_module_key.clone(),
            call.call_span,
        ));
        let result = self.execute_proc(call);
        self.assertion_stack.pop();
        result
    }

    // Compiler-invoked entries have no source call site to add to the trace.
    pub(in crate::comptime) fn execute_proc(
        &mut self,
        call: &ComptimeCall<'a>,
    ) -> Option<ComptimeVmResult> {
        if call.proc_head.params.len() != call.args.len()
            || !call
                .proc_head
                .params
                .iter()
                .all(|param| param.mode == ParamMode::Comptime)
        {
            return None;
        }

        let body = lower_comptime_body(&call.proc_syntax.body)?;

        let mut frame = ComptimeFrame {
            proc_head: call.proc_head.clone(),
            scope_module: call.proc_head.canonical_path.module.clone(),
            scope_container_id: call.proc_head.container_id,
            locals: call
                .proc_head
                .params
                .iter()
                .zip(call.args.iter())
                .map(|(param, arg)| {
                    (
                        param.binding.name.clone(),
                        Self::contextualize_comptime_value(arg.clone(), &param.binding.ty),
                    )
                })
                .collect(),
            local_type_syntaxes: call
                .proc_head
                .params
                .iter()
                .zip(call.arg_type_syntaxes.iter())
                .filter_map(|(param, ty)| Some((param.binding.name.clone(), ty.clone()?)))
                .collect(),
            arg_displays: call.arg_displays.clone(),
            call_span: call.call_span,
        };
        let mut effects = Vec::new();
        let captures = self.assertion_captures.take();
        let result = self.execute_block(&body, &mut frame, &mut effects);
        self.assertion_captures = captures;

        let ControlFlow::Break(value) = result? else {
            return None;
        };
        Some(ComptimeVmResult { value, effects })
    }

    fn execute_block(
        &mut self,
        statements: &[ComptimeStmtIr],
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ControlFlow<ComptimeValue>> {
        for statement in statements {
            match statement {
                ComptimeStmtIr::Assign {
                    root,
                    fields,
                    value,
                } => {
                    let value = self.eval_expr(value, frame, effects)?;
                    assign_local(frame, root, fields, value)?;
                }
                ComptimeStmtIr::Bind { name, value } => {
                    let value = self.eval_expr(value, frame, effects)?;
                    let value = match value {
                        ComptimeValue::StructLiteral {
                            fields,
                            items,
                            span,
                        } => {
                            let provenance = self.call_provenance(frame)?;
                            self.instantiate_struct_literal(
                                GeneratedStructLiteral {
                                    display: Self::local_struct_display(frame, name),
                                    fields,
                                    items,
                                    span,
                                    canonical_path: frame
                                        .proc_head
                                        .canonical_path
                                        .child(name)
                                        .with_instantiation(
                                            InstantiationKey::from_arg_displays(
                                                &frame.arg_displays,
                                            )
                                            .as_str(),
                                        ),
                                    provenance,
                                },
                                frame,
                                effects,
                            )?
                        }
                        other => other,
                    };
                    frame.locals.insert(name.clone(), value);
                }
                ComptimeStmtIr::Expr(expr) => {
                    let _ = self.eval_expr(expr, frame, effects)?;
                }
                ComptimeStmtIr::Match { span, value, arms } => {
                    let matched = self.eval_expr(value, frame, effects)?;
                    let mut matched_arm = false;
                    for arm in arms {
                        let mut pattern_bindings = HashMap::new();
                        if Self::match_pattern(&matched, &arm.pattern, &mut pattern_bindings) {
                            let mut arm_frame = frame.clone();
                            arm_frame.locals.extend(pattern_bindings);
                            if let Some((guard, guard_span)) = &arm.guard {
                                match self.eval_expr(guard, &arm_frame, effects)? {
                                    ComptimeValue::Bool(true) => {}
                                    ComptimeValue::Bool(false) => continue,
                                    actual => {
                                        self.diagnostics.push(
                                            Diagnostic::match_guard_type_mismatch(
                                                display_comptime_value(&actual),
                                                Some(*guard_span),
                                            ),
                                        );
                                        return None;
                                    }
                                }
                            }
                            matched_arm = true;
                            if let ControlFlow::Break(result) =
                                self.execute_block(&arm.block, &mut arm_frame, effects)?
                            {
                                return Some(ControlFlow::Break(result));
                            }
                            for (name, value) in &mut frame.locals {
                                if let Some(updated) = arm_frame.locals.remove(name) {
                                    *value = updated;
                                }
                            }
                            break;
                        }
                    }
                    if !matched_arm {
                        self.diagnostics
                            .push(Diagnostic::comptime_match_no_arm(Some(*span)));
                        return None;
                    }
                }
                ComptimeStmtIr::Return(expr) => {
                    return Some(ControlFlow::Break(self.eval_expr(expr, frame, effects)?));
                }
            }
        }

        Some(ControlFlow::Continue(()))
    }
}
