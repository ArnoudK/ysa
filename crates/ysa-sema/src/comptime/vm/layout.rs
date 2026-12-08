//! `@sizeOf` and `@alignOf` in compile-time code.
//!
//! The VM resolves the aggregates a type reaches and measures it with the same
//! [`crate::layout_of_type`] that runtime `@sizeOf` uses, so both agree.

use super::value_context::aggregate_type_frame;
use super::{VmExit, VmResult};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, DeclHead, Diagnostic, Span,
    StructDecl, Type, VmEffect,
};
use std::collections::HashSet;
use std::sync::Arc;

impl ComptimeVm<'_, '_> {
    /// Evaluates `@sizeOf(T)` or `@alignOf(T)` to a `usize`.
    pub(super) fn eval_layout_builtin(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let display = format!("@{builtin}");
        let [arg] = args else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    display,
                    "exactly one type argument",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let ComptimeValue::Type(ty) = self.eval_expr(arg, frame, effects)? else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    display,
                    "a type as its only argument",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let mut heads = Vec::new();
        self.collect_layout_aggregates(&ty, frame, effects, &mut heads, &mut HashSet::new())?;
        let table = crate::collect_struct_table_from_heads(&heads);
        let Some(layout) = crate::layout_of_type(&ty, &table, crate::default_target_layout())
        else {
            self.diagnostics.push(
                Diagnostic::invalid_builtin_use(
                    builtin,
                    format!(
                        "`{}` has no runtime layout and cannot be measured",
                        ty.display()
                    ),
                    Some(span),
                )
                .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        let value = if builtin == "sizeOf" {
            layout.size
        } else {
            layout.align
        };
        let Ok(value) = i64::try_from(value) else {
            self.diagnostics.push(
                Diagnostic::invalid_builtin_use(
                    builtin,
                    "layout exceeds the supported integer range",
                    Some(span),
                )
                .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        Ok(ComptimeValue::Int {
            value,
            ty: Type::USize,
        })
    }

    /// Collects the definitions of every aggregate `ty` stores inline, with
    /// their field types resolved, so their layouts can be computed.
    fn collect_layout_aggregates(
        &mut self,
        ty: &Type,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
        heads: &mut Vec<DeclHead>,
        seen: &mut HashSet<crate::AggregateKey>,
    ) -> VmResult<()> {
        match ty {
            Type::Aggregate(aggregate) => {
                let Some(key) = aggregate.resolved_key() else {
                    return Err(self.failure(
                        &frame.scope_module,
                        frame.call_span,
                        format!("`{}` is not a resolved type", aggregate.name),
                    ));
                };
                if !seen.insert(key) {
                    return Ok(());
                }
                let head = self.aggregate_definition(aggregate, frame)?;
                let mut type_frame = aggregate_type_frame(&head, frame);
                let mut resolved = StructDecl::clone(&head);
                for field in &mut resolved.fields {
                    field.ty = self.field_type_in_frame(field, &mut type_frame, frame, effects)?;
                    self.collect_layout_aggregates(&field.ty, frame, effects, heads, seen)?;
                }
                heads.push(DeclHead::Struct(Arc::new(resolved)));
                Ok(())
            }
            Type::Option(inner) | Type::Atomic(inner) => {
                self.collect_layout_aggregates(inner, frame, effects, heads, seen)
            }
            Type::FixedArray { element, .. } => {
                self.collect_layout_aggregates(element, frame, effects, heads, seen)
            }
            Type::ErrorUnion { error, payload } => {
                self.collect_layout_aggregates(error, frame, effects, heads, seen)?;
                self.collect_layout_aggregates(payload, frame, effects, heads, seen)
            }
            _ => Ok(()),
        }
    }
}
