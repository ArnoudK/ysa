use crate::comptime::{
    AggregateType, AllocatorKind, Arc, ComptimeCall, ComptimeExprIr, ComptimeFrame, ComptimeTypeIr,
    ComptimeValue, ComptimeVm, Diagnostic, ProcTypeParam, Span, Type, VmEffect,
    builtin_named_comptime_value, comptime_arg_display_in_frame, comptime_instantiation_display,
    display_string_segments, resolve_comptime_proc, type_syntax_from_comptime_expr_in_frame,
    type_syntax_from_comptime_value,
};

impl ComptimeVm<'_, '_> {
    pub(super) fn lower_type_in_frame(
        &mut self,
        ty: &ComptimeTypeIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        match ty {
            ComptimeTypeIr::Resolved(ty) => Some(ty.clone()),
            ComptimeTypeIr::Named(name) if frame.locals.contains_key(name) => {
                match frame.locals.get(name)? {
                    ComptimeValue::Type(ty) => Some(ty.clone()),
                    ComptimeValue::StructLiteral { .. } => {
                        Some(Type::Aggregate(AggregateType::unresolved(name.clone())))
                    }
                    _ => None,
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
                allocator,
                zero_terminated,
                mutable,
            } => {
                let allocator = self.lower_allocator_in_frame(allocator.as_deref(), frame, effects);
                Some(Type::Slice {
                    element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                    zero_terminated: *zero_terminated,
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::UnknownArray {
                element,
                allocator,
                zero_terminated,
                mutable,
            } => {
                let allocator = self.lower_allocator_in_frame(allocator.as_deref(), frame, effects);
                Some(Type::UnknownArray {
                    element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                    zero_terminated: *zero_terminated,
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::FixedArray { element, len } => Some(Type::FixedArray {
                element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                len: *len,
            }),
            ComptimeTypeIr::Option(inner) => Some(Type::Option(Arc::new(
                self.lower_type_in_frame(inner, frame, effects)?,
            ))),
            ComptimeTypeIr::ErrorUnion(error, payload) => Some(Type::ErrorUnion {
                error: Arc::new(self.lower_type_in_frame(error, frame, effects)?),
                payload: Arc::new(self.lower_type_in_frame(payload, frame, effects)?),
            }),
            ComptimeTypeIr::Pointer {
                pointee,
                allocator,
                mutable,
            } => {
                let allocator = self.lower_allocator_in_frame(allocator.as_deref(), frame, effects);
                Some(Type::Pointer {
                    pointee: Arc::new(self.lower_type_in_frame(pointee, frame, effects)?),
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::Proc {
                params,
                return_type,
            } => self.lower_proc_type_in_frame(params, return_type, frame, effects),
            ComptimeTypeIr::Named(name) => self
                .resolve_qualified_type_name_in_frame(name, frame)
                .or_else(|| self.resolve_name_in_frame(name, frame))
                .or_else(|| builtin_named_comptime_value(name))
                .and_then(|value| match value {
                    ComptimeValue::Type(ty) => Some(ty),
                    _ => None,
                })
                .or_else(|| Some(Type::Aggregate(AggregateType::unresolved(name.clone())))),
        }
    }

    fn lower_proc_type_in_frame(
        &mut self,
        params: &[(String, ComptimeTypeIr)],
        return_type: &ComptimeTypeIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        Some(Type::Proc {
            params: params
                .iter()
                .map(|(name, ty)| {
                    Some(ProcTypeParam {
                        name: name.clone(),
                        ty: self.lower_type_in_frame(ty, frame, effects)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?
                .into(),
            return_type: Arc::new(self.lower_type_in_frame(return_type, frame, effects)?),
        })
    }

    fn lower_allocator_in_frame(
        &mut self,
        allocator: Option<&ComptimeExprIr>,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<AllocatorKind> {
        match allocator.and_then(|expr| self.eval_expr(expr, frame, effects)) {
            Some(ComptimeValue::Allocator(allocator)) => Some(allocator),
            _ => None,
        }
    }

    fn lower_comptime_type_call(
        &mut self,
        callee: &[String],
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        let Some(target) = resolve_comptime_proc(
            self.module_envs,
            &frame.scope_module,
            frame.scope_container_id,
            callee,
        ) else {
            self.diagnostics.push(Diagnostic::unknown_comptime_proc(
                display_string_segments(callee, "."),
                Some(span),
            ));
            return None;
        };
        let resolved_args = args
            .iter()
            .map(|arg| self.eval_expr(arg, frame, effects))
            .collect::<Option<Vec<_>>>()?;
        let arg_displays = args
            .iter()
            .zip(&resolved_args)
            .map(|(arg, value)| comptime_arg_display_in_frame(arg, value, frame))
            .collect();
        let arg_type_syntaxes = args
            .iter()
            .zip(&resolved_args)
            .map(|(arg, value)| {
                type_syntax_from_comptime_value(value)
                    .or_else(|| type_syntax_from_comptime_expr_in_frame(arg, frame))
            })
            .collect();
        let call = ComptimeCall {
            declared: target.declared,
            proc_syntax: target.proc_syntax,
            proc_head: target.proc_head,
            caller_module_key: frame.scope_module.clone(),
            args: resolved_args,
            arg_type_syntaxes,
            arg_displays,
            call_span: span,
        };
        let mut result = self.execute_call(&call)?;
        effects.append(&mut result.effects);
        match result.value {
            ComptimeValue::Type(ty) => Some(ty),
            ComptimeValue::StructLiteral { .. } => {
                Some(Type::Aggregate(AggregateType::unresolved(
                    comptime_instantiation_display(call.proc_head, &call.arg_displays),
                )))
            }
            _ => None,
        }
    }

    fn resolve_qualified_type_name_in_frame(
        &mut self,
        name: &str,
        frame: &ComptimeFrame,
    ) -> Option<ComptimeValue> {
        let mut segments = name.split('.');
        let first = segments.next()?;
        let mut current = self.resolve_name_in_frame(first, frame)?;
        for segment in segments {
            current = match current {
                ComptimeValue::Type(Type::Module(path)) => {
                    self.resolve_module_member_value(&path, segment, frame.call_span)?
                }
                _ => return None,
            };
        }
        Some(current)
    }

    fn lower_builtin_type_in_frame(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        match builtin {
            "This" if args.is_empty() => Some(Type::Aggregate(AggregateType::unresolved(
                "@This()".to_string(),
            ))),
            "slice" => {
                if args.len() != 2 {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@slice",
                            "2 arguments",
                            Some(span),
                        ));
                    return None;
                }
                let ComptimeValue::Allocator(allocator) =
                    self.eval_expr(&args[0], frame, effects)?
                else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@slice",
                            "an `Allocator` as its first argument",
                            Some(span),
                        ));
                    return None;
                };
                let ComptimeValue::Type(element) = self.eval_expr(&args[1], frame, effects)? else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@slice",
                            "a type as its second argument",
                            Some(span),
                        ));
                    return None;
                };
                Some(Type::Slice {
                    element: Arc::new(element),
                    zero_terminated: false,
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                })
            }
            "ptr" => {
                if args.len() != 2 {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@ptr",
                            "2 arguments",
                            Some(span),
                        ));
                    return None;
                }
                let ComptimeValue::Allocator(allocator) =
                    self.eval_expr(&args[0], frame, effects)?
                else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@ptr",
                            "an `Allocator` as its first argument",
                            Some(span),
                        ));
                    return None;
                };
                let ComptimeValue::Type(pointee) = self.eval_expr(&args[1], frame, effects)? else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@ptr",
                            "a type as its second argument",
                            Some(span),
                        ));
                    return None;
                };
                Some(Type::Pointer {
                    pointee: Arc::new(pointee),
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                })
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::unknown_builtin_type_constructor(
                        builtin,
                        Some(span),
                    ));
                None
            }
        }
    }
}
