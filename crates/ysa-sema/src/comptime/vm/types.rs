use super::{VmExit, VmResult};
use crate::comptime::{
    AggregateType, Arc, ComptimeExprIr, ComptimeFrame, ComptimeTypeIr, ComptimeValue, ComptimeVm,
    Diagnostic, ProcTypeParam, Span, Type, VmEffect,
};

impl ComptimeVm<'_, '_> {
    pub(super) fn lower_type_in_frame(
        &mut self,
        ty: &ComptimeTypeIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<Type> {
        match ty {
            ComptimeTypeIr::Resolved(ty) => Ok(ty.clone()),
            ComptimeTypeIr::Named(name) if frame.locals.contains_key(name) => {
                match frame.locals.get(name) {
                    Some(ComptimeValue::Type(ty)) => Ok(ty.clone()),
                    _ => Err(self.failure(
                        &frame.scope_module,
                        frame.proc_head.source_name.span,
                        format!("compile-time binding `{name}` does not contain a type"),
                    )),
                }
            }
            ComptimeTypeIr::Call { callee, args, span } => {
                self.lower_comptime_type_call(callee, args, *span, frame, effects)
            }
            ComptimeTypeIr::BuiltinCall {
                builtin,
                args,
                span,
            } => self.lower_builtin_type_in_frame(builtin, args, *span, frame, effects),
            ComptimeTypeIr::Slice {
                element,
                zero_terminated,
                mutable,
            } => Ok(Type::Slice {
                element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                zero_terminated: *zero_terminated,
                mutable: *mutable,
            }),
            ComptimeTypeIr::UnknownArray {
                element,
                zero_terminated,
                mutable,
            } => Ok(Type::UnknownArray {
                element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                zero_terminated: *zero_terminated,
                mutable: *mutable,
            }),
            ComptimeTypeIr::FixedArray { element, len } => Ok(Type::FixedArray {
                element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                len: *len,
            }),
            ComptimeTypeIr::Option(inner) => Ok(Type::Option(Arc::new(
                self.lower_type_in_frame(inner, frame, effects)?,
            ))),
            ComptimeTypeIr::ErrorUnion(error, payload) => Ok(Type::ErrorUnion {
                error: Arc::new(self.lower_type_in_frame(error, frame, effects)?),
                payload: Arc::new(self.lower_type_in_frame(payload, frame, effects)?),
            }),
            ComptimeTypeIr::Pointer { pointee, mutable } => Ok(Type::Pointer {
                pointee: Arc::new(self.lower_type_in_frame(pointee, frame, effects)?),
                mutable: *mutable,
            }),
            ComptimeTypeIr::Proc {
                params,
                return_type,
            } => self.lower_proc_type_in_frame(params, return_type, frame, effects),
            ComptimeTypeIr::Named(name) => {
                match self.resolve_qualified_type_name_in_frame(name, frame, effects)? {
                    ComptimeValue::Type(ty) => Ok(ty),
                    _ => Err(self.failure(
                        &frame.scope_module,
                        frame.proc_head.source_name.span,
                        format!("`{name}` does not name a compile-time type"),
                    )),
                }
            }
        }
    }

    fn lower_proc_type_in_frame(
        &mut self,
        params: &[(String, ComptimeTypeIr)],
        return_type: &ComptimeTypeIr,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<Type> {
        Ok(Type::Proc {
            params: params
                .iter()
                .map(|(name, ty)| {
                    Ok(ProcTypeParam {
                        name: name.clone(),
                        ty: self.lower_type_in_frame(ty, frame, effects)?,
                    })
                })
                .collect::<VmResult<Vec<_>>>()?
                .into(),
            return_type: Arc::new(self.lower_type_in_frame(return_type, frame, effects)?),
        })
    }

    fn lower_comptime_type_call(
        &mut self,
        callee: &[String],
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<Type> {
        match self.eval_comptime_proc_call(callee, args, span, frame, effects)? {
            ComptimeValue::Type(ty) => Ok(ty),
            value => {
                self.diagnostics.push(
                    Diagnostic::comptime_proc_return_type_required(
                        callee.join("."),
                        crate::comptime::display_comptime_value(&value),
                        Some(span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
        }
    }

    fn resolve_qualified_type_name_in_frame(
        &mut self,
        name: &str,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let mut segments = name.split('.');
        let first = segments.next().ok_or_else(|| {
            self.failure(
                &frame.scope_module,
                frame.proc_head.source_name.span,
                "compile-time type path is empty",
            )
        })?;
        let mut current = self.resolve_name_in_frame(first, frame.call_span, frame, effects)?;
        for segment in segments {
            current = match current {
                ComptimeValue::Type(Type::Module(path)) => self.resolve_module_member_value(
                    &path,
                    segment,
                    frame.call_span,
                    frame,
                    effects,
                )?,
                ComptimeValue::Type(Type::Aggregate(aggregate)) => self
                    .resolve_aggregate_member_value(
                        aggregate,
                        segment,
                        frame.call_span,
                        frame,
                        effects,
                    )?,
                _ => {
                    return Err(self.failure(
                        &frame.scope_module,
                        frame.proc_head.source_name.span,
                        format!(
                            "cannot resolve `{segment}` in the compile-time type path `{name}`"
                        ),
                    ));
                }
            };
        }
        Ok(current)
    }

    fn lower_builtin_type_in_frame(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        _frame: &mut ComptimeFrame,
        _effects: &mut Vec<VmEffect>,
    ) -> VmResult<Type> {
        match builtin {
            "This" if args.is_empty() => Ok(Type::Aggregate(AggregateType::unresolved(
                "@This()".to_string(),
            ))),
            _ => {
                self.diagnostics
                    .push(Diagnostic::unknown_builtin_type_constructor(
                        builtin,
                        Some(span),
                    ));
                Err(VmExit::Abort)
            }
        }
    }
}
