//! Lexical scopes, returns, and cleanup in the compile-time interpreter.

use std::collections::{HashMap, HashSet};

use super::{GeneratedStructLiteral, VmExit, VmResult};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeMatchArmIr, ComptimeStmtIr, ComptimeTypeIr,
    ComptimeValue, ComptimeVm, Diagnostic, Span, VmEffect, display_comptime_value,
};

struct Cleanup<'a> {
    block: &'a [ComptimeStmtIr],
    visible: HashSet<String>,
    error_only: bool,
    span: Span,
}

fn assignment_target<'a>(
    frame: &'a mut ComptimeFrame,
    root: &str,
    fields: &[String],
) -> Option<&'a mut ComptimeValue> {
    let mut target = frame.locals.get_mut(root)?;
    for name in fields {
        let ComptimeValue::StructValue(members) = target else {
            return None;
        };
        target = &mut members.iter_mut().find(|(field, _)| field == name)?.1;
    }
    Some(target)
}

pub(super) fn commit_scope(parent: &mut ComptimeFrame, mut child: ComptimeFrame) {
    for (name, value) in &mut parent.locals {
        if let Some(updated) = child.locals.remove(name) {
            *value = updated;
        }
    }
}

impl ComptimeVm<'_, '_> {
    pub(super) fn execute_block(
        &mut self,
        statements: &[ComptimeStmtIr],
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<()> {
        let mut cleanups = Vec::new();
        for statement in statements {
            if let ComptimeStmtIr::Defer {
                span,
                error_only,
                block,
            } = statement
            {
                cleanups.push(Cleanup {
                    block,
                    visible: frame.locals.keys().cloned().collect(),
                    error_only: *error_only,
                    span: *span,
                });
            } else if let Err(exit) = self.execute_statement(statement, frame, effects) {
                if !matches!(exit, VmExit::Abort) {
                    let error_exit = matches!(&exit, VmExit::Return(value)
                        if matches!(value.as_ref(), ComptimeValue::ErrorUnion { is_error: true, .. }));
                    self.execute_cleanups(&cleanups, error_exit, frame, effects)?;
                }
                return Err(exit);
            }
        }
        self.execute_cleanups(&cleanups, false, frame, effects)?;
        Ok(())
    }

    fn execute_cleanups(
        &mut self,
        cleanups: &[Cleanup<'_>],
        error_exit: bool,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<()> {
        for cleanup in cleanups.iter().rev() {
            if cleanup.error_only && !error_exit {
                continue;
            }
            let mut cleanup_frame = frame.clone();
            // Capture binding visibility at registration, but observe values at scope exit.
            cleanup_frame
                .locals
                .retain(|name, _| cleanup.visible.contains(name));
            cleanup_frame
                .local_type_syntaxes
                .retain(|name, _| cleanup.visible.contains(name));
            match self.execute_block(cleanup.block, &mut cleanup_frame, effects) {
                Ok(()) => {}
                Err(VmExit::Abort) => return Err(VmExit::Abort),
                Err(_) => {
                    self.diagnostics.push(
                        Diagnostic::compile_error(
                            "cleanup cannot transfer control out of its block",
                            Some(cleanup.span),
                        )
                        .with_source_path(frame.scope_module.display()),
                    );
                    return Err(VmExit::Abort);
                }
            }
            commit_scope(frame, cleanup_frame);
        }
        Ok(())
    }

    fn execute_statement(
        &mut self,
        statement: &ComptimeStmtIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<()> {
        match statement {
            ComptimeStmtIr::Assign {
                root,
                fields,
                value,
            } => {
                let value = self.eval_expr(value, frame, effects)?;
                let Some(target) = assignment_target(frame, root, fields) else {
                    return Err(self.failure(
                        &frame.scope_module,
                        frame.proc_head.source_name.span,
                        format!("invalid compile-time assignment target `{root}`"),
                    ));
                };
                let expected = match target {
                    ComptimeValue::ErrorUnion { ty, .. } | ComptimeValue::Int { ty, .. } => {
                        Some(ty.clone())
                    }
                    _ => None,
                };
                let value = match expected {
                    Some(ty) => self.contextualize_comptime_value(value, &ty, frame, effects)?,
                    None => value,
                };
                let Some(target) = assignment_target(frame, root, fields) else {
                    return Err(self.failure(
                        &frame.scope_module,
                        frame.proc_head.source_name.span,
                        format!("invalid compile-time assignment target `{root}`"),
                    ));
                };
                *target = value;
            }
            ComptimeStmtIr::Bind { name, ty, value } => {
                self.execute_binding(name, ty.as_ref(), value, frame, effects)?;
            }
            ComptimeStmtIr::Expr(expr) => {
                let _ = self.eval_expr(expr, frame, effects)?;
            }
            ComptimeStmtIr::Match { span, value, arms } => {
                let matched = self.eval_expr(value, frame, effects)?;
                return self.execute_match(&matched, arms, *span, frame, effects);
            }
            ComptimeStmtIr::Loop(statement) => return self.execute_loop(statement, frame, effects),
            ComptimeStmtIr::Break { label, span } => {
                return Err(VmExit::Break {
                    label: label.clone(),
                    span: *span,
                });
            }
            ComptimeStmtIr::Continue { label, span } => {
                return Err(VmExit::Continue {
                    label: label.clone(),
                    span: *span,
                });
            }
            ComptimeStmtIr::Give(expr) => {
                let value = match expr {
                    Some(expr) => self.eval_expr(expr, frame, effects)?,
                    None => ComptimeValue::Unit,
                };
                let Some(ty) = frame.give_type.clone() else {
                    self.diagnostics.push(
                        Diagnostic::give_outside_catch(Some(frame.call_span))
                            .with_source_path(frame.scope_module.display()),
                    );
                    return Err(VmExit::Abort);
                };
                let value = self.contextualize_comptime_value(value, &ty, frame, effects)?;
                return Err(VmExit::Give(Box::new(value)));
            }
            ComptimeStmtIr::Return(expr) => {
                let value = match expr {
                    Some(expr) => self.eval_expr(expr, frame, effects)?,
                    None => ComptimeValue::Unit,
                };
                let value = self.contextualize_comptime_value(
                    value,
                    &frame.proc_head.return_type.clone(),
                    frame,
                    effects,
                )?;
                return Err(VmExit::Return(Box::new(value)));
            }
            ComptimeStmtIr::Defer { span, .. } => {
                self.diagnostics.push(
                    Diagnostic::compile_error(
                        "compiler executed cleanup registration outside a lexical scope",
                        Some(*span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                return Err(VmExit::Abort);
            }
        }
        Ok(())
    }

    fn execute_binding(
        &mut self,
        name: &str,
        ty: Option<&ComptimeTypeIr>,
        expr: &ComptimeExprIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<()> {
        let value = self.eval_expr(expr, frame, effects)?;
        let value = match value {
            ComptimeValue::StructLiteral {
                fields,
                items,
                span,
            } => {
                let provenance = self.call_provenance(frame).ok_or(VmExit::Abort)?;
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
                            .with_instantiation(Self::local_instantiation_key(frame).as_str()),
                        identity: frame
                            .proc_head
                            .canonical_path
                            .child(name)
                            .with_instantiation(Self::local_identity_key(frame).as_str()),
                        provenance,
                    },
                    frame,
                    effects,
                )
                .ok_or(VmExit::Abort)?
            }
            other => other,
        };
        let value = if let Some(ty) = ty {
            let ty = self.lower_type_in_frame(ty, frame, effects)?;
            self.contextualize_comptime_value(value, &ty, frame, effects)?
        } else {
            value
        };
        frame.locals.insert(name.to_string(), value);
        Ok(())
    }

    fn execute_match(
        &mut self,
        matched: &ComptimeValue,
        arms: &[ComptimeMatchArmIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<()> {
        for arm in arms {
            let mut bindings = HashMap::new();
            if !Self::match_pattern(matched, &arm.pattern, &mut bindings) {
                continue;
            }
            let mut arm_frame = frame.clone();
            arm_frame.locals.extend(bindings);
            if let Some((guard, guard_span)) = &arm.guard {
                match self.eval_expr(guard, &mut arm_frame, effects) {
                    Ok(ComptimeValue::Bool(true)) => {}
                    Ok(ComptimeValue::Bool(false)) => {
                        commit_scope(frame, arm_frame);
                        continue;
                    }
                    Err(exit) => {
                        commit_scope(frame, arm_frame);
                        return Err(exit);
                    }
                    Ok(actual) => {
                        self.diagnostics.push(
                            Diagnostic::match_guard_type_mismatch(
                                display_comptime_value(&actual),
                                Some(*guard_span),
                            )
                            .with_source_path(frame.scope_module.display()),
                        );
                        return Err(VmExit::Abort);
                    }
                }
            }
            let result = self.execute_block(&arm.block, &mut arm_frame, effects);
            commit_scope(frame, arm_frame);
            return result;
        }
        self.diagnostics.push(
            Diagnostic::comptime_match_no_arm(Some(span))
                .with_source_path(frame.scope_module.display()),
        );
        Err(VmExit::Abort)
    }
}
