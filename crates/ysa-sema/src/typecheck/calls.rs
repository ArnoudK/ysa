use super::{
    Analyzer, Arc, Diagnostic, Expr, ExprAnalysisCtx, ExprId, ExprKind, ParamMode, ProcHead,
    ScopeStack, Type, Value, builtin_method_name_for_receiver, can_resolve_container_member,
    evaluate_builtin_call, extern_proc_type, find_called_proc_head, find_method_proc_head,
    resolve_container_member, resolve_direct_call, syntax, types_compatible_with_value,
};

#[derive(Clone, Copy)]
struct CallSite {
    expr_id: ExprId,
    span: ysa_diagnostics::Span,
}

impl Analyzer {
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
            self.diagnostics
                .push(Diagnostic::call_argument_count_mismatch(
                    ysa_diagnostics::CallableKind::Method,
                    Some(proc.name.to_string()),
                    proc.params.len() - 1,
                    arg_syntaxes.len(),
                    Some(member_name.span),
                ));
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(
                    Box::new(Expr {
                        expr_id,
                        span: member_name.span,
                        kind: ExprKind::Name(member_name.name.clone()),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: Some(Arc::clone(&resolved_to)),
                    }),
                    vec![receiver],
                ),
                ty: proc.return_type.clone(),
                const_value: None,
                resolved_to: Some(resolved_to),
            });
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
        let default_result = || (proc.return_type.clone(), callee.resolved_to.clone());
        let (ty, resolved_to) = if !proc.comptime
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
                    (resolved_call.ty, resolved_call.resolved_to)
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
            const_value: None,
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
        for (arg, param) in args.iter_mut().zip(params.iter()) {
            let expr = std::mem::replace(arg, placeholder_expr(site.expr_id, arg.span));
            *arg = self.contextualize_expr_type(expr, &param.ty);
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
