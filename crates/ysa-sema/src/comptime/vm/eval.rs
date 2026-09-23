use super::GeneratedStructLiteral;
use crate::comptime::{
    CanonicalPath, ComptimeCall, ComptimeExprIr, ComptimeFrame, ComptimeStructMemberIr,
    ComptimeValue, ComptimeVm, Diagnostic, FieldDecl, InstantiationKey, Span, Type, VmEffect,
    comptime_instantiation_display, display_comptime_value, resolve_comptime_proc, syntax,
    type_syntax_from_comptime_value,
};

impl ComptimeVm<'_, '_> {
    pub(in crate::comptime) fn eval_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let value = self.eval_uncaptured_expr(expr, frame, effects)?;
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
                return None;
            };
            *snapshot = Some(value.clone());
        }
        Some(value)
    }

    fn eval_uncaptured_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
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
            ComptimeExprIr::Int(value) => Some(ComptimeValue::Int(*value)),
            ComptimeExprIr::Bool(value) => Some(ComptimeValue::Bool(*value)),
            ComptimeExprIr::String(value) => Some(ComptimeValue::String(value.clone())),
            ComptimeExprIr::Array(values, _) => values
                .iter()
                .map(|value| self.eval_expr(value, frame, effects))
                .collect::<Option<Vec<_>>>()
                .map(ComptimeValue::Array),
            ComptimeExprIr::StructValue(fields, _) => fields
                .iter()
                .map(|(name, value)| Some((name.clone(), self.eval_expr(value, frame, effects)?)))
                .collect::<Option<Vec<_>>>()
                .map(ComptimeValue::StructValue),
            ComptimeExprIr::OptionNone(_) => Some(ComptimeValue::OptionNone),
            ComptimeExprIr::OptionSome(value, _) => Some(ComptimeValue::OptionSome(Box::new(
                self.eval_expr(value, frame, effects)?,
            ))),
            ComptimeExprIr::Variant {
                type_name,
                name,
                payload,
                ..
            } => Some(ComptimeValue::Variant {
                type_name: type_name.clone(),
                name: name.clone(),
                payload: match payload {
                    Some(payload) => Some(Box::new(self.eval_expr(payload, frame, effects)?)),
                    None => None,
                },
            }),
            ComptimeExprIr::Type(ty) => self
                .lower_type_in_frame(ty, frame, effects)
                .map(ComptimeValue::Type),
            ComptimeExprIr::Name(name, _) => self.resolve_name_in_frame(name, frame),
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
                if *op == syntax::BinaryOpSyntax::Eq {
                    return self.compare_eq(&lhs, &rhs, *span);
                }
                let (ComptimeValue::Int(lhs), ComptimeValue::Int(rhs)) = (lhs, rhs) else {
                    self.diagnostics.push(Diagnostic::invalid_builtin_use(
                        "comptime comparison",
                        "requires two integers for an ordered comparison",
                        Some(*span),
                    ));
                    return None;
                };
                Some(ComptimeValue::Bool(match op {
                    syntax::BinaryOpSyntax::Lt => lhs < rhs,
                    syntax::BinaryOpSyntax::Le => lhs <= rhs,
                    syntax::BinaryOpSyntax::Gt => lhs > rhs,
                    syntax::BinaryOpSyntax::Ge => lhs >= rhs,
                    _ => return None,
                }))
            }
            ComptimeExprIr::Neg(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Int(value) => Some(ComptimeValue::Int(-value)),
                _ => None,
            },
            ComptimeExprIr::Not(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Bool(value) => Some(ComptimeValue::Bool(!value)),
                _ => None,
            },
            ComptimeExprIr::OrElse(inner, fallback, span) => {
                self.eval_orelse(inner, fallback, *span, frame, effects)
            }
        }
    }

    fn eval_orelse(
        &mut self,
        inner: &ComptimeExprIr,
        fallback: &ComptimeExprIr,
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match self.eval_expr(inner, frame, effects)? {
            ComptimeValue::OptionSome(value) => Some(*value),
            ComptimeValue::OptionNone => self.eval_expr(fallback, frame, effects),
            other => {
                self.diagnostics.push(
                    Diagnostic::orelse_requires_option(display_comptime_value(&other), Some(span))
                        .with_source_path(frame.scope_module.display()),
                );
                None
            }
        }
    }

    fn eval_field(
        &mut self,
        base: &ComptimeExprIr,
        field: &str,
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match self.eval_expr(base, frame, effects)? {
            ComptimeValue::Type(Type::Module(path)) => {
                self.resolve_module_member_value(&path, field, span)
            }
            ComptimeValue::Type(Type::Aggregate(aggregate)) => Some(ComptimeValue::Variant {
                type_name: Some(aggregate.name.to_string()),
                name: field.to_string(),
                payload: None,
            }),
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
                value
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::comptime_field_access_unsupported(Some(span)));
                None
            }
        }
    }

    fn eval_struct_type(
        &mut self,
        members: &[ComptimeStructMemberIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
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
                ComptimeStructMemberIr::Item(item) => items.push(item.clone()),
            }
        }
        Some(ComptimeValue::StructLiteral {
            fields,
            items,
            span,
        })
    }

    fn eval_comptime_proc_call(
        &mut self,
        callee: &[String],
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let target = resolve_comptime_proc(
            self.module_envs,
            &frame.scope_module,
            frame.scope_container_id,
            callee,
        )?;
        let call_args = args
            .iter()
            .map(|arg| self.eval_expr(arg, frame, effects))
            .collect::<Option<Vec<_>>>()?;
        let arg_displays = call_args.iter().map(display_comptime_value).collect();
        let arg_type_syntaxes = call_args
            .iter()
            .map(type_syntax_from_comptime_value)
            .collect();
        let call = ComptimeCall {
            declared: target.declared,
            proc_syntax: target.proc_syntax,
            proc_head: target.proc_head,
            caller_module_key: frame.scope_module.clone(),
            args: call_args,
            arg_type_syntaxes,
            arg_displays,
            call_span: span,
        };
        let mut result = self.execute_call(&call)?;
        effects.append(&mut result.effects);
        let ComptimeValue::StructLiteral {
            fields,
            items,
            span,
        } = result.value
        else {
            return Some(result.value);
        };
        self.instantiate_struct_literal(
            GeneratedStructLiteral {
                display: comptime_instantiation_display(call.proc_head, &call.arg_displays),
                fields,
                items,
                span,
                canonical_path: CanonicalPath {
                    module: call.caller_module_key.clone(),
                    segments: call.proc_head.canonical_path.segments.clone(),
                    instantiation: Some(
                        InstantiationKey::from_arg_displays(&call.arg_displays)
                            .as_str()
                            .into(),
                    ),
                },
                provenance: Self::call_provenance_from_call(&call),
            },
            frame,
            effects,
        )
    }
}
