use super::{VmExit, VmResult};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeStructMemberIr, ComptimeValue, ComptimeVm, Diagnostic,
    FieldDecl, Span, Type, VmEffect, display_comptime_value,
};

impl ComptimeVm<'_, '_> {
    pub(in crate::comptime) fn eval_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let diagnostic_start = self.diagnostics.len();
        let result = self.eval_uncaptured_expr(expr, frame, effects);
        for diagnostic in &mut self.diagnostics[diagnostic_start..] {
            if diagnostic.source_path.is_none() {
                diagnostic.source_path = Some(frame.scope_module.display().to_string());
            }
        }
        let value = result?;
        if let Some(captures) = &mut self.assertion_captures
            && let Some(span) = crate::comptime::assertion::capture_span(expr)
        {
            // The linear lookup is bounded by the 64-capture limit.
            let Some((_, snapshot)) = captures.iter_mut().find(|(source, _)| *source == span)
            else {
                self.diagnostics.push(
                    Diagnostic::compile_error("assertion capture has no source slot", Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                return Err(VmExit::Abort);
            };
            *snapshot = Some(value.clone());
        }
        Ok(value)
    }

    fn eval_uncaptured_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        match expr {
            ComptimeExprIr::Assert {
                condition,
                condition_span,
                message,
                span,
            } => self.eval_assertion(
                condition,
                *condition_span,
                message.as_deref(),
                *span,
                frame,
                effects,
            ),
            ComptimeExprIr::Int(value) => Ok(ComptimeValue::integer(*value)),
            ComptimeExprIr::Bool(value) => Ok(ComptimeValue::Bool(*value)),
            ComptimeExprIr::String(value) => Ok(ComptimeValue::String(value.clone())),
            ComptimeExprIr::Array(values, _) => values
                .iter()
                .map(|value| self.eval_expr(value, frame, effects))
                .collect::<VmResult<Vec<_>>>()
                .map(ComptimeValue::Array),
            ComptimeExprIr::StructValue(ty, fields, _) => {
                self.eval_struct_value(ty, fields, frame, effects)
            }
            ComptimeExprIr::OptionNone(_) => Ok(ComptimeValue::OptionNone),
            ComptimeExprIr::OptionSome(value, _) => Ok(ComptimeValue::OptionSome(Box::new(
                self.eval_expr(value, frame, effects)?,
            ))),
            ComptimeExprIr::Variant {
                owner,
                name,
                payload,
                span,
            } => self.eval_variant(owner, name, payload.as_deref(), *span, frame, effects),
            ComptimeExprIr::Type(ty) => self
                .lower_type_in_frame(ty, frame, effects)
                .map(ComptimeValue::Type),
            ComptimeExprIr::Name(name, span) => {
                self.resolve_name_in_frame(name, *span, frame, effects)
            }
            ComptimeExprIr::Field {
                base,
                field,
                field_span,
                ..
            } => self.eval_field(base, field, *field_span, frame, effects),
            ComptimeExprIr::StructType { members, span } => {
                self.eval_struct_type(members, *span, frame, effects)
            }
            ComptimeExprIr::BuiltinCall {
                builtin,
                args,
                span,
            } => self.eval_builtin_call(builtin, args, *span, frame, effects),
            ComptimeExprIr::Call { callee, args, span } => {
                self.eval_comptime_proc_call(callee, args, *span, frame, effects)
            }
            ComptimeExprIr::Compare(lhs, op, rhs, span) => {
                let lhs = self.eval_expr(lhs, frame, effects)?;
                let rhs = self.eval_expr(rhs, frame, effects)?;
                self.eval_compare_values(lhs, *op, rhs, *span)
            }
            ComptimeExprIr::Binary(lhs, op, rhs, span) => {
                let lhs = self.eval_expr(lhs, frame, effects)?;
                let rhs = self.eval_expr(rhs, frame, effects)?;
                self.eval_integer_binary(lhs, *op, rhs, *span)
            }
            ComptimeExprIr::Neg(inner, span) => {
                let value = self.eval_expr(inner, frame, effects)?;
                self.eval_integer_binary(
                    ComptimeValue::integer(0),
                    crate::BinaryOp::Sub,
                    value,
                    *span,
                )
            }
            ComptimeExprIr::Not(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Bool(value) => Ok(ComptimeValue::Bool(!value)),
                _ => Err(self.failure(
                    &frame.scope_module,
                    frame.proc_head.source_name.span,
                    "`not` requires a boolean compile-time operand",
                )),
            },
            ComptimeExprIr::Try(value, span) => self.eval_try(value, *span, frame, effects),
            ComptimeExprIr::Catch {
                value,
                binding,
                block,
                span,
            } => self.eval_catch(value, binding.as_deref(), block, *span, frame, effects),
            ComptimeExprIr::OrElse(inner, fallback, span) => {
                self.eval_orelse(inner, fallback, *span, frame, effects)
            }
            ComptimeExprIr::Logical(lhs, op, rhs, span) => {
                self.eval_logical(lhs, *op, rhs, *span, frame, effects)
            }
        }
    }

    /// Evaluates `and` / `or` with the same short-circuit rule as runtime code:
    /// the right operand runs only when the left operand does not decide the result.
    fn eval_logical(
        &mut self,
        lhs: &ComptimeExprIr,
        op: ysa_syntax::LogicalOpSyntax,
        rhs: &ComptimeExprIr,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let left = self.eval_logical_operand(lhs, op, "left", span, frame, effects)?;
        match (op, left) {
            (ysa_syntax::LogicalOpSyntax::And, false) => Ok(ComptimeValue::Bool(false)),
            (ysa_syntax::LogicalOpSyntax::Or, true) => Ok(ComptimeValue::Bool(true)),
            _ => self
                .eval_logical_operand(rhs, op, "right", span, frame, effects)
                .map(ComptimeValue::Bool),
        }
    }

    fn eval_logical_operand(
        &mut self,
        operand: &ComptimeExprIr,
        op: ysa_syntax::LogicalOpSyntax,
        side: &str,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<bool> {
        match self.eval_expr(operand, frame, effects)? {
            ComptimeValue::Bool(value) => Ok(value),
            other => {
                self.diagnostics.push(
                    Diagnostic::logical_operator_requires_bool(
                        op.keyword(),
                        side,
                        display_comptime_value(&other),
                        Some(span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
        }
    }

    fn eval_orelse(
        &mut self,
        inner: &ComptimeExprIr,
        fallback: &ComptimeExprIr,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        match self.eval_expr(inner, frame, effects)? {
            ComptimeValue::OptionSome(value) => Ok(*value),
            ComptimeValue::OptionNone => self.eval_expr(fallback, frame, effects),
            other => {
                self.diagnostics.push(
                    Diagnostic::orelse_requires_option(display_comptime_value(&other), Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
        }
    }

    fn eval_field(
        &mut self,
        base: &ComptimeExprIr,
        field: &str,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        match self.eval_expr(base, frame, effects)? {
            ComptimeValue::Type(Type::Module(path)) => {
                self.resolve_module_member_value(&path, field, span, frame, effects)
            }
            ComptimeValue::Type(Type::Aggregate(aggregate)) => {
                self.resolve_aggregate_member_value(aggregate, field, span, frame, effects)
            }
            ComptimeValue::StructValue(fields) => {
                let value = fields
                    .into_iter()
                    .find_map(|(name, value)| (name == field).then_some(value));
                if value.is_none() {
                    self.diagnostics.push(Diagnostic::unknown_struct_field(
                        "comptime value",
                        field,
                        Some(span),
                    ));
                }
                value.ok_or(VmExit::Abort)
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::comptime_field_access_unsupported(Some(span)));
                Err(VmExit::Abort)
            }
        }
    }

    fn eval_struct_type(
        &mut self,
        members: &[ComptimeStructMemberIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let mut fields = Vec::new();
        let mut items = Vec::new();
        for member in members {
            match member {
                ComptimeStructMemberIr::Field(field) => fields.push(FieldDecl {
                    name: field.name.clone(),
                    definition_span: field.definition_span,
                    mutable: field.mutable,
                    ty: self.lower_type_in_frame(&field.ty, frame, effects)?,
                }),
                // Capture factory locals before its lexical scope is unwound.
                ComptimeStructMemberIr::Item(item) => items.push(
                    crate::comptime::instantiate::instantiate_item_syntax(item, frame),
                ),
            }
        }
        Ok(ComptimeValue::StructLiteral {
            fields,
            items,
            span,
        })
    }
}
