use super::{
    AggregateType, AllocatorKind, Analyzer, Arc, Diagnostic, Expr, ExprAnalysisCtx, ExprId,
    ExprKind, ParamMode, ProcHead, ResolvedKind, ResolvedName, ScopeStack, Type, Value,
    analyze_binary_expr, analyze_compare_expr, builtin_method_name_for_receiver,
    can_resolve_container_member, evaluate_builtin_call, extern_proc_type, find_called_proc_head,
    find_method_for_type, find_method_proc_head, find_protocol_by_identity,
    protocol_method_signature_matches, resolve_container_member, resolve_direct_call,
    substitute_protocol_self, syntax, types_compatible_with_value,
};

#[derive(Clone, Copy)]
struct CallSite {
    expr_id: ExprId,
    span: ysa_diagnostics::Span,
}

impl Analyzer {
    pub(super) fn finish_protocol_object(
        &mut self,
        expr_id: ExprId,
        callee: Expr,
        args: Vec<Expr>,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        match args.len() {
            1 => {
                let protocol = args[0].clone();
                self.finish_protocol_type(expr_id, callee, args, &protocol, ctx)
            }
            2 => self.finish_protocol_value(expr_id, &callee, &args, &args[0], &args[1], ctx),
            _ => {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_count_mismatch(
                        "@protocol",
                        "a protocol, optionally followed by one explicitly allocated object pointer",
                        Some(callee.span),
                    ));
                invalid_protocol_expr(expr_id, &callee, &args)
            }
        }
    }

    fn finish_protocol_type(
        &mut self,
        expr_id: ExprId,
        callee: Expr,
        args: Vec<Expr>,
        protocol: &Expr,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        let Some(identity) = protocol_identity(protocol, ctx) else {
            self.invalid_protocol_argument(protocol);
            return invalid_protocol_expr(expr_id, &callee, &args);
        };
        Expr {
            expr_id,
            span: callee.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty: Type::Type,
            const_value: Some(Value::Type(Type::DynamicProtocol(identity))),
            resolved_to: None,
        }
    }

    fn finish_protocol_value(
        &mut self,
        expr_id: ExprId,
        callee: &Expr,
        args: &[Expr],
        protocol_arg: &Expr,
        object: &Expr,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        let Some(protocol_identity) = protocol_identity(protocol_arg, ctx) else {
            self.invalid_protocol_argument(protocol_arg);
            return invalid_protocol_expr(expr_id, callee, args);
        };
        let Some(protocol) = find_protocol_by_identity(
            &protocol_identity,
            ctx.heads,
            ctx.module_registry,
            ctx.local_module,
        ) else {
            self.invalid_protocol_argument(protocol_arg);
            return invalid_protocol_expr(expr_id, callee, args);
        };
        let Type::Pointer {
            pointee,
            gc_managed: false,
            allocator,
            ..
        } = &object.ty
        else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@protocol",
                    "a non-GC object pointer as its second argument",
                    Some(object.span),
                ));
            return invalid_protocol_expr(expr_id, callee, args);
        };
        if matches!(allocator, Some(AllocatorKind::Stack))
            || (allocator.is_none() && matches!(object.kind, ExprKind::AddressOf(_)))
        {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@protocol",
                    "an explicitly allocated non-stack object pointer",
                    Some(object.span),
                ));
            return invalid_protocol_expr(expr_id, callee, args);
        }
        let actual_ty = pointee.as_ref();
        let methods = self.collect_protocol_methods(protocol, protocol_arg, object, actual_ty, ctx);
        if methods.len() != protocol.methods.len() {
            return invalid_protocol_expr(expr_id, callee, args);
        }
        Expr {
            expr_id,
            span: callee.span,
            kind: ExprKind::ProtocolObject {
                object: Box::new(object.clone()),
                methods,
            },
            ty: Type::DynamicProtocol(protocol_identity),
            const_value: None,
            resolved_to: None,
        }
    }

    fn collect_protocol_methods(
        &mut self,
        protocol: &crate::ProtocolDecl,
        protocol_arg: &Expr,
        object: &Expr,
        actual_ty: &Type,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Vec<Arc<ResolvedName>> {
        let mut methods = Vec::with_capacity(protocol.methods.len());
        for required in &protocol.methods {
            let Some(receiver) = required.params.first() else {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        "@protocol",
                        format!("protocol method `{}` with a receiver", required.name),
                        Some(protocol_arg.span),
                    ));
                continue;
            };
            let expected_receiver = substitute_protocol_self(&receiver.binding.ty, actual_ty);
            if !types_compatible_with_value(&expected_receiver, &object.ty, None) {
                self.diagnostics
                    .push(Diagnostic::protocol_method_signature_mismatch(
                        actual_ty.display(),
                        protocol.name.clone(),
                        required.name.clone(),
                        Some(object.span),
                    ));
                continue;
            }
            if required
                .params
                .iter()
                .skip(1)
                .any(|param| type_mentions_protocol_self(&param.binding.ty))
                || type_mentions_protocol_self(&required.return_type)
            {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        "@protocol",
                        format!(
                            "method `{}` to use `Self` only in its receiver parameter",
                            required.name
                        ),
                        Some(protocol_arg.span),
                    ));
                continue;
            }
            let Some(actual) = find_method_for_type(
                actual_ty,
                &required.name,
                ctx.decl_table,
                ctx.heads,
                ctx.module_registry,
                ctx.local_module,
            ) else {
                self.diagnostics.push(Diagnostic::protocol_missing_method(
                    actual_ty.display(),
                    protocol.name.clone(),
                    required.name.clone(),
                    Some(object.span),
                ));
                continue;
            };
            if !protocol_method_signature_matches(actual_ty, required, actual) {
                self.diagnostics
                    .push(Diagnostic::protocol_method_signature_mismatch(
                        actual_ty.display(),
                        protocol.name.clone(),
                        required.name.clone(),
                        Some(object.span),
                    ));
                continue;
            }
            let definition_module_id = if actual.canonical_path.module == *ctx.local_module {
                ctx.local_module_id
            } else {
                let Some(module) = ctx
                    .module_registry
                    .get_by_module_key(&actual.canonical_path.module)
                else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@protocol",
                            format!(
                                "a registered module for method `{}`",
                                actual.canonical_path.mangle()
                            ),
                            Some(object.span),
                        ));
                    continue;
                };
                module.module_id
            };
            methods.push(Arc::new(ResolvedName {
                name: actual.name.to_string(),
                decl_id: Some(actual.decl_id),
                definition_module: actual.canonical_path.module.clone(),
                definition_module_id,
                definition_span: actual.source_name.span,
                kind: ResolvedKind::ContainerMember,
                canonical_path: Some(actual.canonical_path.clone()),
            }));
        }
        methods
    }

    fn invalid_protocol_argument(&mut self, protocol: &Expr) {
        self.diagnostics
            .push(Diagnostic::builtin_argument_expectation_mismatch(
                "@protocol",
                "a protocol declaration as its first argument",
                Some(protocol.span),
            ));
    }

    pub(super) fn analyze_method_call(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let base = self.analyze_expr(base_syntax, ctx, env);
        if matches!(base.ty, Type::Flags { .. })
            && matches!(member_name.name.as_str(), "has_all" | "has_any" | "without")
        {
            return Some(self.analyze_flags_method_call(
                expr_id,
                base,
                member_name,
                arg_syntaxes,
                ctx,
                env,
            ));
        }
        if let Some(builtin_name) = builtin_method_name_for_receiver(&base.ty, &member_name.name) {
            return self.analyze_builtin_method_call(
                CallSite {
                    expr_id,
                    span: member_name.span,
                },
                builtin_name,
                base,
                arg_syntaxes,
                ctx,
                env,
            );
        }
        if matches!(base.ty, Type::DynamicProtocol(_)) {
            return self.analyze_dynamic_protocol_method_call(
                expr_id,
                base,
                member_name,
                arg_syntaxes,
                ctx,
                env,
            );
        }
        let (proc, resolved_to) = find_method_proc_head(&base, &member_name.name, ctx)?;
        let first_param = proc.params.first()?;
        let receiver = self.method_receiver_expr(
            expr_id,
            base_syntax,
            &base,
            &first_param.binding.ty,
            ctx,
            env,
        )?;

        if proc.params.len() != arg_syntaxes.len() + 1 {
            return Some(self.invalid_method_arity_expr(
                expr_id,
                member_name,
                &proc,
                receiver,
                resolved_to,
                arg_syntaxes.len(),
            ));
        }

        let mut args = Vec::with_capacity(arg_syntaxes.len() + 1);
        args.push(receiver);
        for (arg_syntax, param) in arg_syntaxes.iter().zip(proc.params.iter().skip(1)) {
            let arg = if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type {
                self.analyze_type_argument_expr(
                    arg_syntax,
                    ctx.current_container_id,
                    ctx.heads,
                    ctx.decl_table,
                    ctx.local_module,
                    ctx.module_registry,
                )?
            } else {
                self.analyze_expr(arg_syntax, ctx, env)
            };
            args.push(self.contextualize_expr_type(arg, &param.binding.ty));
        }

        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Name(member_name.name.clone()),
            ty: Type::Unknown,
            const_value: None,
            resolved_to: Some(Arc::clone(&resolved_to)),
        };
        let (ty, resolved_to) = if let Some(resolved_call) =
            resolve_direct_call(&callee, &args, ctx, &mut self.diagnostics)
        {
            if let Some(specialization_use) = resolved_call.specialization_use {
                self.specialization_uses.push(specialization_use);
            }
            (resolved_call.ty, resolved_call.resolved_to)
        } else {
            (proc.return_type.clone(), Some(Arc::clone(&resolved_to)))
        };
        Some(Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty,
            const_value: None,
            resolved_to,
        })
    }

    fn analyze_flags_method_call(
        &mut self,
        expr_id: ExprId,
        base: Expr,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Expr {
        if arg_syntaxes.len() != 1 {
            self.diagnostics
                .push(Diagnostic::call_argument_count_mismatch(
                    ysa_diagnostics::CallableKind::Method,
                    Some(member_name.name.clone()),
                    1,
                    arg_syntaxes.len(),
                    Some(member_name.span),
                ));
            return Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Name(member_name.name.clone()),
                ty: Type::Unknown,
                const_value: None,
                resolved_to: None,
            };
        }

        let argument = self.analyze_expr(&arg_syntaxes[0], ctx, env);
        let argument = self.contextualize_expr_type(argument, &base.ty);
        let intersection = self.flags_binary_expr(
            Box::new(base.clone()),
            crate::BinaryOp::BitAnd,
            Box::new(argument.clone()),
            member_name.span,
        );

        match member_name.name.as_str() {
            "has_all" => {
                self.flags_equality_expr(expr_id, intersection, argument, member_name.span)
            }
            "has_any" => {
                let empty = Expr {
                    expr_id: self.alloc_expr_id(),
                    span: member_name.span,
                    kind: ExprKind::Int(0),
                    ty: base.ty,
                    const_value: Some(Value::Int(0)),
                    resolved_to: None,
                };
                let equality_id = self.alloc_expr_id();
                let equals_empty =
                    self.flags_equality_expr(equality_id, intersection, empty, member_name.span);
                let const_value = match equals_empty.const_value {
                    Some(Value::Bool(value)) => Some(Value::Bool(!value)),
                    _ => None,
                };
                Expr {
                    expr_id,
                    span: member_name.span,
                    kind: ExprKind::Not(Box::new(equals_empty)),
                    ty: Type::Bool,
                    const_value,
                    resolved_to: None,
                }
            }
            "without" => {
                // `base XOR (base AND removed)` clears exactly the requested known bits and
                // avoids synthesizing an integer complement outside the nominal flags type.
                let removed = self.flags_binary_expr(
                    Box::new(base.clone()),
                    crate::BinaryOp::BitAnd,
                    Box::new(argument),
                    member_name.span,
                );
                let mut result = self.flags_binary_expr(
                    Box::new(base),
                    crate::BinaryOp::BitXor,
                    Box::new(removed),
                    member_name.span,
                );
                result.expr_id = expr_id;
                result
            }
            _ => unreachable!("flags method dispatch only accepts known intrinsic methods"),
        }
    }

    fn flags_binary_expr(
        &mut self,
        lhs: Box<Expr>,
        op: crate::BinaryOp,
        rhs: Box<Expr>,
        span: ysa_diagnostics::Span,
    ) -> Expr {
        let (ty, const_value) = analyze_binary_expr(&lhs, op, &rhs, span, &mut self.diagnostics);
        Expr {
            expr_id: self.alloc_expr_id(),
            span,
            kind: ExprKind::Binary(lhs, op, rhs),
            ty,
            const_value,
            resolved_to: None,
        }
    }

    fn flags_equality_expr(
        &mut self,
        expr_id: ExprId,
        lhs: Expr,
        rhs: Expr,
        span: ysa_diagnostics::Span,
    ) -> Expr {
        let (ty, const_value) = analyze_compare_expr(
            &lhs,
            crate::CompareOp::Eq,
            &rhs,
            span,
            &mut self.diagnostics,
        );
        Expr {
            expr_id,
            span,
            kind: ExprKind::Compare(Box::new(lhs), crate::CompareOp::Eq, Box::new(rhs)),
            ty,
            const_value,
            resolved_to: None,
        }
    }

    fn invalid_method_arity_expr(
        &mut self,
        expr_id: ExprId,
        member_name: &syntax::NameExprSyntax,
        proc: &ProcHead,
        receiver: Expr,
        resolved_to: Arc<ResolvedName>,
        actual_count: usize,
    ) -> Expr {
        self.diagnostics
            .push(Diagnostic::call_argument_count_mismatch(
                ysa_diagnostics::CallableKind::Method,
                Some(proc.name.to_string()),
                proc.params.len() - 1,
                actual_count,
                Some(member_name.span),
            ));
        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Name(member_name.name.clone()),
            ty: Type::Unknown,
            const_value: None,
            resolved_to: Some(Arc::clone(&resolved_to)),
        };
        Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Call(Box::new(callee), vec![receiver]),
            ty: proc.return_type.clone(),
            const_value: None,
            resolved_to: Some(resolved_to),
        }
    }

    fn analyze_dynamic_protocol_method_call(
        &mut self,
        expr_id: ExprId,
        base: Expr,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let Type::DynamicProtocol(identity) = &base.ty else {
            return None;
        };
        let protocol =
            find_protocol_by_identity(identity, ctx.heads, ctx.module_registry, ctx.local_module)?;
        let method_index_usize = protocol
            .methods
            .iter()
            .position(|method| method.name == member_name.name)?;
        let Ok(method_index) = u32::try_from(method_index_usize) else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@protocol",
                    "a protocol with at most 2^32 methods",
                    Some(member_name.span),
                ));
            return None;
        };
        let method = &protocol.methods[method_index_usize];
        let runtime_params = method.params.get(1..)?;
        if runtime_params.len() != arg_syntaxes.len() {
            self.diagnostics
                .push(Diagnostic::call_argument_count_mismatch(
                    ysa_diagnostics::CallableKind::Method,
                    Some(method.name.to_string()),
                    runtime_params.len(),
                    arg_syntaxes.len(),
                    Some(member_name.span),
                ));
        }
        let args = arg_syntaxes
            .iter()
            .zip(runtime_params)
            .map(|(syntax, param)| {
                let arg = self.analyze_expr(syntax, ctx, env);
                self.contextualize_expr_type(arg, &param.binding.ty)
            })
            .collect();
        let method_module_id = if method.canonical_path.module == *ctx.local_module {
            ctx.local_module_id
        } else {
            ctx.module_registry
                .get_by_module_key(&method.canonical_path.module)?
                .module_id
        };
        let resolved_to = Arc::new(ResolvedName {
            name: method.name.to_string(),
            decl_id: Some(method.decl_id),
            definition_module: method.canonical_path.module.clone(),
            definition_module_id: method_module_id,
            definition_span: method.source_name.span,
            kind: ResolvedKind::ProtocolMethod,
            canonical_path: Some(method.canonical_path.clone()),
        });
        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::ProtocolMethod {
                object: Box::new(base),
                method_index,
                name: member_name.name.clone(),
            },
            ty: Type::Proc {
                params: runtime_params
                    .iter()
                    .map(|param| crate::ProcTypeParam {
                        name: param.binding.name.clone(),
                        ty: param.binding.ty.clone(),
                    })
                    .collect(),
                c_variadic: false,
                return_type: Arc::new(method.return_type.clone()),
            },
            const_value: None,
            resolved_to: Some(Arc::clone(&resolved_to)),
        };
        Some(Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty: method.return_type.clone(),
            const_value: None,
            resolved_to: Some(resolved_to),
        })
    }

    fn analyze_builtin_method_call(
        &mut self,
        site: CallSite,
        builtin: syntax::BuiltinKind,
        base: Expr,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let mut args = Vec::with_capacity(arg_syntaxes.len() + 1);
        args.push(base);
        for (index, arg_syntax) in arg_syntaxes.iter().enumerate() {
            let arg = if matches!(
                builtin,
                syntax::BuiltinKind::AllocatorCreate | syntax::BuiltinKind::AllocatorAlloc
            ) && index == 0
            {
                self.analyze_type_argument_expr(
                    arg_syntax,
                    ctx.current_container_id,
                    ctx.heads,
                    ctx.decl_table,
                    ctx.local_module,
                    ctx.module_registry,
                )?
            } else {
                self.analyze_expr(arg_syntax, ctx, env)
            };
            args.push(arg);
        }
        let callee = Expr {
            expr_id: site.expr_id,
            span: site.span,
            kind: ExprKind::Builtin(builtin.clone()),
            ty: Type::Unknown,
            const_value: Some(Value::Builtin(builtin)),
            resolved_to: None,
        };
        let (ty, const_value, resolved_to) =
            evaluate_builtin_call(&callee, &args, ctx, &mut self.diagnostics);
        Some(Expr {
            expr_id: site.expr_id,
            span: site.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty,
            const_value,
            resolved_to,
        })
    }

    pub(super) fn analyze_container_member_call(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let analyzed_base = self.analyze_expr(base_syntax, ctx, env);
        let base = if can_resolve_container_member(&analyzed_base)
            || matches!(analyzed_base.ty, Type::Aggregate(_))
        {
            analyzed_base
        } else {
            self.analyze_type_argument_expr(
                base_syntax,
                ctx.current_container_id,
                ctx.heads,
                ctx.decl_table,
                ctx.local_module,
                ctx.module_registry,
            )?
        };
        if !can_resolve_container_member(&base) {
            return None;
        }

        let (ty, const_value, resolved_to) = resolve_container_member(
            &base,
            &member_name.name,
            member_name.span,
            ctx.local_module,
            ctx.decl_table,
            ctx.module_registry,
            &mut self.diagnostics,
        );
        if matches!(ty, Type::Unknown) && const_value.is_none() && resolved_to.is_none() {
            return None;
        }

        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Field(Box::new(base), member_name.name.clone()),
            ty,
            const_value,
            resolved_to,
        };

        let called_proc = find_called_proc_head(
            &callee,
            ctx.heads,
            ctx.module_registry,
            ctx.local_module,
            ctx.local_module_id,
        )
        .map(|(proc, _)| proc);
        let args = self.analyze_container_call_args(arg_syntaxes, called_proc, ctx, env);
        let site = CallSite {
            expr_id,
            span: member_name.span,
        };
        if let Some(proc) = called_proc {
            return Some(self.finish_proc_container_call(site, callee, args, proc, ctx));
        }
        if let Some(extern_ty) = extern_proc_type(&callee).cloned() {
            return Some(self.finish_extern_container_call(site, callee, args, &extern_ty));
        }

        None
    }

    fn analyze_container_call_args(
        &mut self,
        syntaxes: &[syntax::ExprSyntax],
        proc: Option<&ProcHead>,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Vec<Expr> {
        syntaxes
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                if matches!(
                    proc.and_then(|proc| proc.params.get(index)),
                    Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
                ) && let Some(type_expr) = self.analyze_type_argument_expr(
                    arg,
                    ctx.current_container_id,
                    ctx.heads,
                    ctx.decl_table,
                    ctx.local_module,
                    ctx.module_registry,
                ) {
                    type_expr
                } else {
                    self.analyze_expr(arg, ctx, env)
                }
            })
            .collect()
    }

    fn finish_proc_container_call(
        &mut self,
        site: CallSite,
        callee: Expr,
        mut args: Vec<Expr>,
        proc: &ProcHead,
        ctx: &ExprAnalysisCtx<'_>,
    ) -> Expr {
        for (arg, param) in args.iter_mut().zip(&proc.params) {
            let expr = std::mem::replace(arg, placeholder_expr(site.expr_id, arg.span));
            *arg = self.contextualize_expr_type(expr, &param.binding.ty);
        }
        let default_result = || (proc.return_type.clone(), None, callee.resolved_to.clone());
        let (ty, const_value, resolved_to) = if !proc.comptime
            && proc
                .params
                .iter()
                .any(|param| param.mode == ParamMode::Comptime)
        {
            resolve_direct_call(&callee, &args, ctx, &mut self.diagnostics).map_or_else(
                default_result,
                |resolved_call| {
                    if let Some(specialization_use) = resolved_call.specialization_use {
                        self.specialization_uses.push(specialization_use);
                    }
                    (
                        resolved_call.ty,
                        resolved_call.const_value,
                        resolved_call.resolved_to,
                    )
                },
            )
        } else {
            default_result()
        };
        Expr {
            expr_id: site.expr_id,
            span: site.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty,
            const_value,
            resolved_to,
        }
    }

    fn finish_extern_container_call(
        &mut self,
        site: CallSite,
        callee: Expr,
        mut args: Vec<Expr>,
        extern_ty: &Type,
    ) -> Expr {
        let Type::Proc {
            params,
            return_type,
            c_variadic,
        } = extern_ty
        else {
            self.diagnostics.push(Diagnostic::compile_error(
                "compiler resolved an extern procedure without a procedure type",
                Some(site.span),
            ));
            return Expr {
                expr_id: site.expr_id,
                span: site.span,
                kind: ExprKind::Call(Box::new(callee), args),
                ty: Type::Unknown,
                const_value: None,
                resolved_to: None,
            };
        };
        self.diagnose_capturing_c_callbacks(&args, params);
        if let Some(Value::ExternProc {
            gc_mode,
            callback_bindings,
            ..
        }) = callee.const_value.as_ref()
        {
            super::ffi_boundaries::diagnose_callback_call(
                &args,
                params,
                callback_bindings,
                *gc_mode,
                &mut self.diagnostics,
            );
        }
        for (arg, param) in args.iter_mut().zip(params.iter()) {
            let expr = std::mem::replace(arg, placeholder_expr(site.expr_id, arg.span));
            *arg = self.contextualize_expr_type(expr, &param.ty);
        }
        if !*c_variadic && args.len() != params.len() {
            self.diagnostics
                .push(Diagnostic::call_argument_count_mismatch(
                    ysa_diagnostics::CallableKind::ExternProc,
                    None,
                    params.len(),
                    args.len(),
                    Some(site.span),
                ));
        }
        Expr {
            expr_id: site.expr_id,
            span: site.span,
            kind: ExprKind::Call(Box::new(callee), args),
            ty: return_type.as_ref().clone(),
            const_value: None,
            resolved_to: None,
        }
    }

    pub(super) fn diagnose_capturing_c_callbacks(
        &mut self,
        args: &[Expr],
        params: &[crate::ProcTypeParam],
    ) {
        for (arg, param) in args.iter().zip(params) {
            if !matches!(param.ty, Type::Proc { .. }) {
                continue;
            }
            let ExprKind::Call(callee, _) = &arg.kind else {
                continue;
            };
            if matches!(callee.kind, ExprKind::Builtin(syntax::BuiltinKind::Closure)) {
                self.diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                    "C callback argument",
                    "a noncapturing procedure; pass state through an explicit userdata pointer and noncapturing trampoline",
                    Some(arg.span),
                ));
            }
        }
    }

    pub(super) fn method_receiver_expr(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        base: &Expr,
        expected_ty: &Type,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        if types_compatible_with_value(expected_ty, &base.ty, base.const_value.as_ref()) {
            return Some(self.contextualize_expr_type(base.clone(), expected_ty));
        }

        let Type::Pointer { pointee, .. } = expected_ty else {
            return None;
        };
        if !types_compatible_with_value(pointee, &base.ty, base.const_value.as_ref()) {
            return None;
        }

        let receiver_syntax =
            syntax::ExprSyntax::AddressOf(Box::new(base_syntax.clone()), base.span);
        let receiver = self.analyze_expr(&receiver_syntax, ctx, env);
        if receiver.ty == Type::Unknown {
            return Some(receiver);
        }
        Some(self.contextualize_expr_type(
            Expr {
                expr_id,
                ..receiver
            },
            expected_ty,
        ))
    }
}

fn invalid_protocol_expr(expr_id: ExprId, callee: &Expr, args: &[Expr]) -> Expr {
    Expr {
        expr_id,
        span: callee.span,
        kind: ExprKind::Call(Box::new(callee.clone()), args.to_vec()),
        ty: Type::Unknown,
        const_value: None,
        resolved_to: None,
    }
}

fn protocol_identity(protocol: &Expr, ctx: &ExprAnalysisCtx<'_>) -> Option<AggregateType> {
    let resolved = protocol.resolved_to.as_ref()?;
    let identity = AggregateType {
        decl_id: resolved.decl_id?,
        module_key: Some(resolved.definition_module.clone()),
        generated_identity: None,
        name: resolved.name.clone().into(),
    };
    find_protocol_by_identity(&identity, ctx.heads, ctx.module_registry, ctx.local_module)?;
    Some(identity)
}

fn type_mentions_protocol_self(ty: &Type) -> bool {
    match ty {
        Type::Aggregate(aggregate) => aggregate.name.as_ref() == "Self",
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element)
        | Type::Atomic(element)
        | Type::Pointer {
            pointee: element, ..
        } => type_mentions_protocol_self(element),
        Type::ErrorUnion { error, payload } => {
            type_mentions_protocol_self(error) || type_mentions_protocol_self(payload)
        }
        Type::Proc {
            params,
            return_type,
            ..
        } => {
            params
                .iter()
                .any(|param| type_mentions_protocol_self(&param.ty))
                || type_mentions_protocol_self(return_type)
        }
        _ => false,
    }
}

fn placeholder_expr(expr_id: ExprId, span: ysa_diagnostics::Span) -> Expr {
    Expr {
        expr_id,
        span,
        kind: ExprKind::OptionNone,
        ty: Type::Unknown,
        const_value: None,
        resolved_to: None,
    }
}
