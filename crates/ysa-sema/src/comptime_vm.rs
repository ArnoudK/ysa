// Comptime VM implementation (execution, frames, eval_expr, execute_block)

use super::*;

impl<'a, 'b> ComptimeVm<'a, 'b> {
    pub(super) fn new(
        module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
        target: Option<Target>,
        seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
        next_decl_id: &'b mut u32,
        next_container_id: &'b mut u32,
        diagnostics: &'b mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            module_envs,
            target,
            seen_instantiations,
            next_decl_id,
            next_container_id,
            diagnostics,
        }
    }

    pub(super) fn execute_call(&mut self, call: &ComptimeCall<'a>) -> Option<ComptimeVmResult> {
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
                .map(|(param, arg)| (param.binding.name.clone(), arg.clone()))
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
        let result = self.execute_block(&body, &mut frame, &mut effects);

        Some(ComptimeVmResult {
            value: result?,
            effects,
        })
    }

    fn execute_block(
        &mut self,
        statements: &[ComptimeStmtIr],
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        for statement in statements {
            match statement {
                ComptimeStmtIr::Bind { name, value } => {
                    let value = self.eval_expr(value, frame, effects)?;
                    let value = match value {
                        ComptimeValue::StructLiteral {
                            fields,
                            items,
                            span,
                        } => self.instantiate_struct_literal(
                            self.local_struct_display(frame, name),
                            fields,
                            items,
                            frame,
                            span,
                            frame
                                .proc_head
                                .canonical_path
                                .child(name)
                                .with_instantiation(frame.arg_displays.join(",")),
                            self.call_provenance(frame),
                            effects,
                        ),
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
                        if self.match_pattern(&matched, &arm.pattern) {
                            matched_arm = true;
                            let mut arm_frame = frame.clone();
                            if let Some(result) =
                                self.execute_block(&arm.block, &mut arm_frame, effects)
                            {
                                return Some(result);
                            }
                            break;
                        }
                    }
                    if !matched_arm {
                        self.diagnostics.push(Diagnostic::error(
                            "comptime match did not match any arm",
                            Some(*span),
                        ));
                        return None;
                    }
                }
                ComptimeStmtIr::Return(expr) => {
                    return self.eval_expr(expr, frame, effects);
                }
            }
        }

        None
    }

    pub(super) fn collect_link_directives(
        &mut self,
        expr: &syntax::ExprSyntax,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Vec<LinkDirective>> {
        let syntax::ExprSyntax::Call(callee, args) = expr else {
            return None;
        };
        let syntax::ExprSyntax::Builtin(name) = callee.as_ref() else {
            return None;
        };
        if name.name == "linkSystemLibrary" {
            self.diagnostics.push(Diagnostic::error(
                "`@linkSystemLibrary` is not valid YSA; use `@link(@systemLibrary(\"name\"))`",
                Some(name.span),
            ));
            return None;
        }
        if name.name != "link" {
            return None;
        }
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "@link expects a single comptime `Link` or `LinkSet` value",
                Some(syntax_expr_span(expr)),
            ));
            return None;
        }

        let Some(link_expr) = lower_comptime_expr(&args[0]) else {
            self.diagnostics.push(Diagnostic::error(
                "@link expects a comptime expression that the VM can evaluate",
                Some(syntax_expr_span(&args[0])),
            ));
            return None;
        };

        match self.eval_expr(&link_expr, frame, effects)? {
            ComptimeValue::Link(link) => Some(vec![link]),
            ComptimeValue::LinkSet(links) => Some(links),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "@link expects a comptime `Link` or `LinkSet` result",
                    Some(syntax_expr_span(&args[0])),
                ));
                None
            }
        }
    }

    pub(super) fn eval_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match expr {
            ComptimeExprIr::Int(value) => Some(ComptimeValue::Int(*value)),
            ComptimeExprIr::Bool(value) => Some(ComptimeValue::Bool(*value)),
            ComptimeExprIr::String(value) => Some(ComptimeValue::String(value.clone())),
            ComptimeExprIr::Name(name) => self.resolve_name_in_frame(name, frame),
            ComptimeExprIr::Field(base, field, span) => {
                let base = self.eval_expr(base, frame, effects)?;
                match base {
                    ComptimeValue::Target(target) => match field.as_str() {
                        "kind" => Some(ComptimeValue::TargetKind(target_kind_value(target.kind()))),
                        "arch" => Some(ComptimeValue::TargetArch(target_arch_value(target.arch))),
                        "os" => Some(ComptimeValue::TargetOs(target_os_value(target.os))),
                        "triple" => Some(ComptimeValue::String(match target.kind() {
                            TargetKind::Native => target.llvm_triple().to_string(),
                            TargetKind::JavaScript => "javascript".to_string(),
                        })),
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
								format!(
									"@target() has no field `{field}`; expected `kind`, `arch`, `os`, or `triple`"
								),
								Some(*span),
							));
                            None
                        }
                    },
                    ComptimeValue::Type(Type::Module(path)) => {
                        self.resolve_module_member_value(&path, field, *span)
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
							"comptime field access is only supported on `@target()` or module values",
							Some(*span),
						));
                        None
                    }
                }
            }
            ComptimeExprIr::StructType { members, span } => {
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
                    fields: fields.into(),
                    items,
                    span: *span,
                })
            }
            ComptimeExprIr::BuiltinCall {
                builtin,
                args,
                span,
            } => self.eval_builtin_call(builtin, args, *span, frame, effects),
            ComptimeExprIr::Call { callee, args, span } => {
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
                let arg_displays = call_args
                    .iter()
                    .map(display_comptime_value)
                    .collect::<Vec<_>>();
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
                    call_span: *span,
                };
                let mut eval_result = self.execute_call(&call)?;
                effects.append(&mut eval_result.effects);
                let display = comptime_instantiation_display(call.proc_head, &call.arg_displays);
                match eval_result.value {
                    ComptimeValue::StructLiteral {
                        fields,
                        items,
                        span,
                    } => Some(self.instantiate_struct_literal(
                        display,
                        fields,
                        items,
                        frame,
                        span,
                        CanonicalPath {
                            module: call.caller_module_key.clone(),
                            segments: call.proc_head.canonical_path.segments.clone(),
                            instantiation: Some(call.arg_displays.join(",").into()),
                        },
                        self.call_provenance_from_call(&call),
                        effects,
                    )),
                    other => Some(other),
                }
            }
            ComptimeExprIr::CompareEq(lhs, rhs) => {
                let lhs = self.eval_expr(lhs, frame, effects)?;
                let rhs = self.eval_expr(rhs, frame, effects)?;
                self.compare_eq(lhs, rhs, frame.call_span)
            }
            ComptimeExprIr::Neg(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Int(value) => Some(ComptimeValue::Int(-value)),
                _ => None,
            },
            ComptimeExprIr::Not(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Bool(value) => Some(ComptimeValue::Bool(!value)),
                _ => None,
            },
        }
    }

    fn eval_builtin_call(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match builtin {
            "target" => {
                if !args.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "@target expects no arguments",
                        Some(span),
                    ));
                    return None;
                }
                match self.target {
                    Some(target) => Some(ComptimeValue::Target(target)),
                    None => {
                        self.diagnostics.push(Diagnostic::error(
							"@target is only available when the compiler has an explicit build target",
							Some(span),
						));
                        None
                    }
                }
            }
            "compileError" => {
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "@compileError expects one string argument",
                        Some(span),
                    ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let message = self.expect_string_value(
                    resolved,
                    span,
                    "@compileError expects a string argument",
                )?;
                self.diagnostics.push(Diagnostic::error(
                    format!("@compileError: {message}"),
                    Some(span),
                ));
                None
            }
            "systemLibrary" => {
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "@systemLibrary expects one string argument",
                        Some(span),
                    ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let name = self.expect_string_value(
                    resolved,
                    span,
                    "@systemLibrary expects a string argument",
                )?;
                Some(ComptimeValue::Link(LinkDirective {
                    span,
                    kind: LinkDirectiveKind::SystemLibrary,
                    name,
                }))
            }
            "jsModule" => {
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "@jsModule expects one string argument",
                        Some(span),
                    ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let name = self.expect_string_value(
                    resolved,
                    span,
                    "@jsModule expects a string argument",
                )?;
                Some(ComptimeValue::Link(LinkDirective {
                    span,
                    kind: LinkDirectiveKind::JsModule,
                    name,
                }))
            }
            "linkSet" => {
                let mut links = Vec::new();
                for arg in args {
                    match self.eval_expr(arg, frame, effects)? {
                        ComptimeValue::Link(link) => links.push(link),
                        ComptimeValue::LinkSet(nested) => links.extend(nested),
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "@linkSet expects `Link` or `LinkSet` arguments",
                                Some(span),
                            ));
                            return None;
                        }
                    }
                }
                Some(ComptimeValue::LinkSet(links))
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    format!("unknown comptime builtin `@{builtin}`"),
                    Some(span),
                ));
                None
            }
        }
    }

    fn resolve_name_in_frame(
        &mut self,
        name: &str,
        frame: &ComptimeFrame,
    ) -> Option<ComptimeValue> {
        if let Some(value) = frame.locals.get(name) {
            return Some(value.clone());
        }

        let declared = call_declared_module(frame, self.module_envs);
        let env = self.module_envs.get(&declared.module_key)?;
        if let Some(member) = env
            .decl_table
            .resolve_in_scope(frame.scope_container_id, name)
        {
            if let Some(value) = member
                .const_value
                .as_ref()
                .and_then(comptime_value_from_semantic_value)
            {
                return Some(value);
            }
            if let Type::Aggregate(aggregate) = &member.ty {
                return Some(ComptimeValue::Type(Type::Aggregate(aggregate.clone())));
            }
        }

        resolve_named_comptime_value(name, declared)
    }

    fn resolve_module_member_value(
        &mut self,
        path: &CanonicalPath,
        field: &str,
        span: Span,
    ) -> Option<ComptimeValue> {
        let Some(env) = self.module_envs.get(&path.module) else {
            self.diagnostics.push(Diagnostic::error(
                format!("unknown module `{}`", path.module.display()),
                Some(span),
            ));
            return None;
        };
        let Some(member) = env.decl_table.resolve_member(ContainerId(0), field) else {
            self.diagnostics.push(Diagnostic::error(
                format!("module `{}` has no member `{field}`", path.module.display()),
                Some(span),
            ));
            return None;
        };
        if let Some(value) = member
            .const_value
            .as_ref()
            .and_then(comptime_value_from_semantic_value)
        {
            return Some(value);
        }
        if let Type::Aggregate(aggregate) = &member.ty {
            return Some(ComptimeValue::Type(Type::Aggregate(aggregate.clone())));
        }
        None
    }

    fn expect_string_value(
        &mut self,
        value: ComptimeValue,
        span: Span,
        message: &str,
    ) -> Option<String> {
        match value {
            ComptimeValue::String(value) | ComptimeValue::Enum(value) => Some(value),
            ComptimeValue::TargetKind(value) => {
                Some(value.display().trim_start_matches('.').to_string())
            }
            ComptimeValue::TargetArch(value) => {
                Some(value.display().trim_start_matches('.').to_string())
            }
            ComptimeValue::TargetOs(value) => {
                Some(value.display().trim_start_matches('.').to_string())
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::error(message, Some(span)));
                None
            }
        }
    }

    fn compare_eq(
        &mut self,
        lhs: ComptimeValue,
        rhs: ComptimeValue,
        span: Span,
    ) -> Option<ComptimeValue> {
        let result = match (&lhs, &rhs) {
            (ComptimeValue::Int(lhs), ComptimeValue::Int(rhs)) => Some(lhs == rhs),
            (ComptimeValue::Bool(lhs), ComptimeValue::Bool(rhs)) => Some(lhs == rhs),
            (ComptimeValue::String(lhs), ComptimeValue::String(rhs)) => Some(lhs == rhs),
            (ComptimeValue::Enum(lhs), ComptimeValue::Enum(rhs)) => Some(lhs == rhs),
            _ => match (comptime_tag_name(&lhs), comptime_tag_name(&rhs)) {
                (Some(lhs), Some(rhs)) => Some(lhs == rhs),
                _ => None,
            },
        };

        match result {
            Some(value) => Some(ComptimeValue::Bool(value)),
            None => {
                self.diagnostics.push(Diagnostic::error(
                    "comptime equality comparisons require matching comptime values",
                    Some(span),
                ));
                None
            }
        }
    }

    fn match_pattern(
        &mut self,
        value: &ComptimeValue,
        pattern: &syntax::MatchPatternSyntax,
    ) -> bool {
        match pattern {
            syntax::MatchPatternSyntax::Wildcard(_) => true,
            syntax::MatchPatternSyntax::Int(expected, _) => {
                matches!(value, ComptimeValue::Int(actual) if actual == expected)
            }
            syntax::MatchPatternSyntax::Bool(expected, _) => {
                matches!(value, ComptimeValue::Bool(actual) if actual == expected)
            }
            syntax::MatchPatternSyntax::String(expected, _) => {
                matches!(value, ComptimeValue::String(actual) if actual == expected)
            }
            syntax::MatchPatternSyntax::TagVariant {
                name,
                binding,
                span,
            } => {
                if binding.is_some() {
                    self.diagnostics.push(Diagnostic::error(
                        "comptime matches do not support payload captures",
                        Some(*span),
                    ));
                    return false;
                }
                comptime_tag_name(value).is_some_and(|actual| actual == name)
            }
            syntax::MatchPatternSyntax::OptionNone(span)
            | syntax::MatchPatternSyntax::OptionSome { span, .. } => {
                self.diagnostics.push(Diagnostic::error(
					"comptime matches currently support only `_`, integers, booleans, strings, and enum-like `.<name>` patterns",
					Some(*span),
				));
                false
            }
        }
    }

    fn lower_type_in_frame(
        &mut self,
        ty: &ComptimeTypeIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        match ty {
            ComptimeTypeIr::Named(name) if frame.locals.contains_key(name) => {
                match frame.locals.get(name)? {
                    ComptimeValue::Type(ty) => Some(ty.clone()),
                    ComptimeValue::StructLiteral { .. } => {
                        Some(Type::Aggregate(AggregateType::unresolved(name.clone())))
                    }
                    ComptimeValue::Target(_)
                    | ComptimeValue::Enum(_)
                    | ComptimeValue::Allocator(_)
                    | ComptimeValue::TargetKind(_)
                    | ComptimeValue::TargetArch(_)
                    | ComptimeValue::TargetOs(_)
                    | ComptimeValue::Link(_)
                    | ComptimeValue::LinkSet(_)
                    | ComptimeValue::Int(_)
                    | ComptimeValue::Bool(_)
                    | ComptimeValue::String(_) => None,
                }
            }
            ComptimeTypeIr::Call { callee, args, span } => {
                let Some(target) = resolve_comptime_proc(
                    self.module_envs,
                    &frame.scope_module,
                    frame.scope_container_id,
                    callee,
                ) else {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown comptime proc `{}`", callee.join(".")),
                        Some(*span),
                    ));
                    return None;
                };
                let resolved_args = args
                    .iter()
                    .map(|arg| self.eval_expr(arg, frame, effects))
                    .collect::<Option<Vec<_>>>()?;
                let arg_displays = args
                    .iter()
                    .zip(resolved_args.iter())
                    .map(|(arg, value)| comptime_arg_display_in_frame(arg, value, frame))
                    .collect::<Vec<_>>();
                let arg_type_syntaxes = args
                    .iter()
                    .zip(resolved_args.iter())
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
                    call_span: *span,
                };
                let mut eval_result = self.execute_call(&call)?;
                effects.append(&mut eval_result.effects);
                let display = comptime_instantiation_display(call.proc_head, &call.arg_displays);
                match eval_result.value {
                    ComptimeValue::Type(ty) => Some(ty),
                    ComptimeValue::StructLiteral { .. } => {
                        Some(Type::Aggregate(AggregateType::unresolved(display)))
                    }
                    ComptimeValue::Target(_)
                    | ComptimeValue::Enum(_)
                    | ComptimeValue::Allocator(_)
                    | ComptimeValue::TargetKind(_)
                    | ComptimeValue::TargetArch(_)
                    | ComptimeValue::TargetOs(_)
                    | ComptimeValue::Link(_)
                    | ComptimeValue::LinkSet(_)
                    | ComptimeValue::Int(_)
                    | ComptimeValue::Bool(_)
                    | ComptimeValue::String(_) => None,
                }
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
                let allocator = allocator
                    .as_ref()
                    .and_then(|expr| self.eval_expr(expr, frame, effects))
                    .and_then(|value| match value {
                        ComptimeValue::Allocator(allocator) => Some(allocator),
                        _ => None,
                    });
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
                let allocator = allocator
                    .as_ref()
                    .and_then(|expr| self.eval_expr(expr, frame, effects))
                    .and_then(|value| match value {
                        ComptimeValue::Allocator(allocator) => Some(allocator),
                        _ => None,
                    });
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
                let allocator = allocator
                    .as_ref()
                    .and_then(|expr| self.eval_expr(expr, frame, effects))
                    .and_then(|value| match value {
                        ComptimeValue::Allocator(allocator) => Some(allocator),
                        _ => None,
                    });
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
            } => Some(Type::Proc {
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
            }),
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

    pub(super) fn instantiate_struct_literal(
        &mut self,
        display: String,
        fields: Vec<FieldDecl>,
        items: Vec<syntax::ItemSyntax>,
        frame: &ComptimeFrame,
        span: Span,
        canonical_path: CanonicalPath,
        provenance: Provenance,
        effects: &mut Vec<VmEffect>,
    ) -> ComptimeValue {
        let declared = self
            .module_envs
            .get(&canonical_path.module)
            .map(|env| env.declared)
            .unwrap_or_else(|| {
                panic!(
                    "missing comptime module env for `{}`",
                    canonical_path.module.display()
                )
            });
        if !self.seen_instantiations.contains_key(&display) {
            let decl_id = DeclId(*self.next_decl_id);
            *self.next_decl_id += 1;
            let container_id = ContainerId(*self.next_container_id);
            *self.next_container_id += 1;
            self.seen_instantiations
                .insert(display.clone(), (decl_id, container_id));
            effects.push(VmEffect::Register(RegistrationRequest::Struct {
                head: StructDecl {
                    decl_id,
                    container_id,
                    parent_container_id: declared.root_container,
                    canonical_path: canonical_path.clone(),
                    name: display.clone(),
                    kind: AggregateKind::Struct,
                    definition_span: span,
                    note: None,
                    fields: fields.into(),
                },
                container: Container {
                    container_id,
                    kind: ContainerKind::Struct,
                    name: Some(display.clone()),
                    decl_id: Some(decl_id),
                    parent_container_id: Some(declared.root_container),
                    canonical_path: canonical_path.clone(),
                    members: crate::ContainerMembers::new(),
                },
                provenance: provenance.clone(),
            }));
            let this_ty = Type::Aggregate(AggregateType {
                decl_id,
                module_key: Some(canonical_path.module.clone()),
                name: display.clone().into(),
            });
            self.register_generated_members(
                &items,
                frame,
                &canonical_path,
                container_id,
                &this_ty,
                &provenance,
                effects,
            );
        }
        let (decl_id, _) = self
            .seen_instantiations
            .get(&display)
            .copied()
            .expect("generated struct instantiation recorded");
        ComptimeValue::Type(Type::Aggregate(AggregateType {
            decl_id,
            module_key: Some(canonical_path.module),
            name: display.into(),
        }))
    }

    fn register_generated_members(
        &mut self,
        items: &[syntax::ItemSyntax],
        frame: &ComptimeFrame,
        parent_path: &CanonicalPath,
        parent_container_id: ContainerId,
        this_ty: &Type,
        provenance: &Provenance,
        effects: &mut Vec<VmEffect>,
    ) {
        for item in items {
            match item {
				syntax::ItemSyntax::Directive(_) => {}
				syntax::ItemSyntax::Proc(proc) => {
					let proc = instantiate_proc_syntax(proc, frame);
					let decl_id = DeclId(*self.next_decl_id);
					*self.next_decl_id += 1;
					let params = proc
						.params
						.iter()
						.map(|param| {
							let mut ty = lower_comptime_type(&param.ty)
								.and_then(|ty| self.lower_type_in_frame(&ty, frame, effects))
								.unwrap_or_else(|| lower_type(&param.ty));
							substitute_this_type(&mut ty, this_ty);
							ProcParam {
								mode: comptime_proc_param_mode(proc.comptime, &ty),
								binding: Binding {
									name: param.name.clone(),
									definition_span: param.name_span,
									note: None,
									ty,
									reassignable: param.mutable,
									mutable: param.mutable,
								},
								constraints: ProtocolConstraints::new(),
							}
						})
						.collect::<Vec<_>>();
					let mut return_type = proc
						.return_type
						.as_ref()
						.and_then(|ty| {
							lower_comptime_type(ty)
								.and_then(|ty| self.lower_type_in_frame(&ty, frame, effects))
						})
						.or_else(|| proc.return_type.as_ref().map(lower_type))
						.unwrap_or(Type::Unit);
					substitute_this_type(&mut return_type, this_ty);
					let head = ProcHead {
						decl_id,
						container_id: parent_container_id,
						canonical_path: parent_path.child(&proc.name),
						name: proc.name.clone(),
						definition_span: proc.name_span,
						note: proc.note.clone(),
						comptime: proc.comptime,
						params: params.into(),
						return_type,
					};
					let proc_syntax = proc_syntax_from_head(&proc, &head);
					effects.push(VmEffect::Register(RegistrationRequest::Proc {
						head: head.clone(),
						syntax: Some(proc_syntax),
						provenance: provenance.clone(),
					}));
					effects.push(VmEffect::Register(RegistrationRequest::ContainerMember {
						container_id: parent_container_id,
						member_decl_id: head.decl_id,
						provenance: provenance.clone(),
					}));
				}
				syntax::ItemSyntax::Const(item) => {
					let item = instantiate_const_syntax(item, frame);
					let decl_id = DeclId(*self.next_decl_id);
					*self.next_decl_id += 1;
					let head = ConstHead {
						decl_id,
						container_id: parent_container_id,
						canonical_path: parent_path.child(&item.name),
						name: item.name.clone(),
						definition_span: item.name_span,
						note: item.note.clone(),
					};
					effects.push(VmEffect::Register(RegistrationRequest::Const {
						head: head.clone(),
						syntax: Some(item),
						provenance: provenance.clone(),
					}));
					effects.push(VmEffect::Register(RegistrationRequest::ContainerMember {
						container_id: parent_container_id,
						member_decl_id: head.decl_id,
						provenance: provenance.clone(),
					}));
				}
				syntax::ItemSyntax::Struct(_)
				| syntax::ItemSyntax::Protocol(_)
				| syntax::ItemSyntax::Tag(_)
				| syntax::ItemSyntax::Error(_) => self.diagnostics.push(Diagnostic::error(
					"generated anonymous structs currently only support nested `proc` and `const` items",
					Some(provenance.origin_span),
				)),
			}
        }
    }

    fn local_struct_display(&self, frame: &ComptimeFrame, binding_name: &str) -> String {
        if frame.arg_displays.is_empty() {
            format!("{}::{}", frame.proc_head.name, binding_name)
        } else {
            format!(
                "{}({})::{}",
                frame.proc_head.name,
                frame.arg_displays.join(", "),
                binding_name
            )
        }
    }

    fn call_provenance(&self, frame: &ComptimeFrame) -> Provenance {
        let declared = call_declared_module(frame, self.module_envs);
        Provenance {
            origin_module_key: declared.module_key.clone(),
            origin_span: frame.call_span,
            origin_decl_id: Some(frame.proc_head.decl_id),
            origin_container_id: Some(frame.proc_head.container_id),
            instantiation_key: Some(InstantiationKey(frame.arg_displays.join(","))),
        }
    }

    fn call_provenance_from_call(&self, call: &ComptimeCall<'a>) -> Provenance {
        Provenance {
            origin_module_key: call.declared.module_key.clone(),
            origin_span: call.call_span,
            origin_decl_id: Some(call.proc_head.decl_id),
            origin_container_id: Some(call.proc_head.container_id),
            instantiation_key: Some(InstantiationKey(call.arg_displays.join(","))),
        }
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
                        .push(Diagnostic::error("@slice expects 2 arguments", Some(span)));
                    return None;
                }
                let allocator = match self.eval_expr(&args[0], frame, effects)? {
                    ComptimeValue::Allocator(allocator) => allocator,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@slice expects an `Allocator` as its first argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                let element = match self.eval_expr(&args[1], frame, effects)? {
                    ComptimeValue::Type(ty) => ty,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@slice expects a type as its second argument",
                            Some(span),
                        ));
                        return None;
                    }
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
                        .push(Diagnostic::error("@ptr expects 2 arguments", Some(span)));
                    return None;
                }
                let allocator = match self.eval_expr(&args[0], frame, effects)? {
                    ComptimeValue::Allocator(allocator) => allocator,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@ptr expects an `Allocator` as its first argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                let pointee = match self.eval_expr(&args[1], frame, effects)? {
                    ComptimeValue::Type(ty) => ty,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@ptr expects a type as its second argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                Some(Type::Pointer {
                    pointee: Arc::new(pointee),
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                })
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    format!("unknown builtin type constructor `@{builtin}`"),
                    Some(span),
                ));
                None
            }
        }
    }
}
