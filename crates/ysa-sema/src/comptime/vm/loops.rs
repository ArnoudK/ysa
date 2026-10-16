//! Loop sources and labeled exits share lexical cleanup with other language exits.

use std::{iter::Enumerate, ops::RangeInclusive, vec::IntoIter};

use super::{VmExit, VmResult, control::commit_scope};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeLoopIr, ComptimeLoopSourceIr, ComptimeValue, ComptimeVm,
    Diagnostic, VmEffect, display_comptime_value,
};

pub(super) const ITERATION_LIMIT: usize = 100_000;

enum Cursor<'a> {
    While(&'a ComptimeExprIr),
    Range(RangeInclusive<i128>, crate::Type),
    Values(Enumerate<IntoIter<ComptimeValue>>),
}

impl ComptimeVm<'_, '_> {
    pub(super) fn execute_loop(
        &mut self,
        statement: &ComptimeLoopIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<()> {
        let mut cursor = self.loop_cursor(statement, frame, effects)?;
        let mut iteration_index = 0;
        while let Some(values) = self.next_iteration(&mut cursor, statement, frame, effects)? {
            let Some(remaining) = self.remaining_loop_iterations.checked_sub(1) else {
                self.diagnostics.push(
                    Diagnostic::compile_error(
                        format!(
                            "compile-time evaluation exceeds {ITERATION_LIMIT} loop iterations"
                        ),
                        Some(statement.span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                return Err(VmExit::Abort);
            };
            self.remaining_loop_iterations = remaining;
            let mut iteration = frame.clone();
            iteration.loop_path.push((statement.span, iteration_index));
            iteration_index += 1;
            iteration.locals.extend(
                statement
                    .bindings
                    .iter()
                    .cloned()
                    .zip(values.into_iter().flatten()),
            );
            let result = self.execute_block(&statement.body, &mut iteration, effects);
            commit_scope(frame, iteration);
            match result {
                Ok(()) => {}
                Err(VmExit::Continue { label, .. })
                    if label.is_none() || label == statement.label => {}
                Err(VmExit::Break { label, .. }) if label.is_none() || label == statement.label => {
                    return Ok(());
                }
                Err(exit) => return Err(exit),
            }
        }
        Ok(())
    }

    fn loop_cursor<'s>(
        &mut self,
        statement: &'s ComptimeLoopIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<Cursor<'s>> {
        match &statement.source {
            ComptimeLoopSourceIr::While(condition) => Ok(Cursor::While(condition)),
            ComptimeLoopSourceIr::Values(expr) => {
                if !(1..=2).contains(&statement.bindings.len()) {
                    self.diagnostics.push(
                        Diagnostic::invalid_for_binding_count(
                            ysa_diagnostics::ForSourceKind::Slice,
                            Some(statement.span),
                        )
                        .with_source_path(frame.scope_module.display()),
                    );
                    return Err(VmExit::Abort);
                }
                match self.eval_expr(expr, frame, effects)? {
                    ComptimeValue::Array(values) => {
                        Ok(Cursor::Values(values.into_iter().enumerate()))
                    }
                    actual => {
                        self.diagnostics.push(
                            Diagnostic::invalid_for_source(
                                display_comptime_value(&actual),
                                Some(statement.span),
                            )
                            .with_source_path(frame.scope_module.display()),
                        );
                        Err(VmExit::Abort)
                    }
                }
            }
            ComptimeLoopSourceIr::Range {
                start,
                end,
                inclusive,
            } => {
                if statement.bindings.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::invalid_for_binding_count(
                            ysa_diagnostics::ForSourceKind::Range,
                            Some(statement.span),
                        )
                        .with_source_path(frame.scope_module.display()),
                    );
                    return Err(VmExit::Abort);
                }
                let start = self.eval_expr(start, frame, effects)?;
                let end = self.eval_expr(end, frame, effects)?;
                let (start, end, mut ty) = self.integer_operands(start, end, statement.span)?;
                if ty == crate::Type::ConstInt {
                    ty = crate::Type::I64;
                }
                let start = crate::integer::magnitude(&ty, start)
                    .map_err(|error| self.integer_error(error, &ty, statement.span))?;
                let end = crate::integer::magnitude(&ty, end)
                    .map_err(|error| self.integer_error(error, &ty, statement.span))?;
                // i128 holds every YSA integer endpoint and the preceding value.
                let last = if *inclusive { end } else { end - 1 };
                Ok(Cursor::Range(start..=last, ty))
            }
        }
    }

    fn next_iteration(
        &mut self,
        cursor: &mut Cursor<'_>,
        statement: &ComptimeLoopIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<Option<[Option<ComptimeValue>; 2]>> {
        match cursor {
            Cursor::While(condition) => match self.eval_expr(condition, frame, effects)? {
                ComptimeValue::Bool(true) => Ok(Some([None, None])),
                ComptimeValue::Bool(false) => Ok(None),
                actual => {
                    self.diagnostics.push(
                        Diagnostic::while_condition_type_mismatch(
                            display_comptime_value(&actual),
                            Some(statement.span),
                        )
                        .with_source_path(frame.scope_module.display()),
                    );
                    Err(VmExit::Abort)
                }
            },
            Cursor::Range(values, ty) => values
                .next()
                .map(|value| {
                    let value = crate::integer::from_magnitude(value)
                        .map_err(|error| self.integer_error(error, ty, statement.span))?;
                    Ok([
                        Some(ComptimeValue::Int {
                            value,
                            ty: ty.clone(),
                        }),
                        None,
                    ])
                })
                .transpose(),
            Cursor::Values(values) => {
                let Some((index, value)) = values.next() else {
                    return Ok(None);
                };
                if statement.bindings.len() == 1 {
                    return Ok(Some([Some(value), None]));
                }
                let Ok(index) = i64::try_from(index) else {
                    self.diagnostics.push(
                        Diagnostic::compile_error(
                            "compile-time loop index exceeds the integer representation",
                            Some(statement.span),
                        )
                        .with_source_path(frame.scope_module.display()),
                    );
                    return Err(VmExit::Abort);
                };
                Ok(Some([
                    Some(ComptimeValue::Int {
                        value: index,
                        ty: crate::Type::U64,
                    }),
                    Some(value),
                ]))
            }
        }
    }
}
