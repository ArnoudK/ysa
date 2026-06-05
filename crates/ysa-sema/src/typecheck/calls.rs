use super::*;

impl Analyzer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn analyze_method_call(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let base = self.analyze_expr(
            base_syntax,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        );
        if let Some(builtin_name) = builtin_method_name_for_receiver(&base.ty, &member_name.name) {
            let mut analyzed_args = Vec::with_capacity(arg_syntaxes.len() + 1);
            analyzed_args.push(base.clone());
            for (index, arg_syntax) in arg_syntaxes.iter().enumerate() {
                let arg = if matches!(
                    builtin_name,
                    syntax::BuiltinKind::AllocatorCreate | syntax::BuiltinKind::AllocatorAlloc
                ) && index == 0
                {
                    self.analyze_type_argument_expr(
                        arg_syntax,
                        current_container_id,
                        heads,
                        decl_table,
                        module_registry,
                    )?
                } else {
                    self.analyze_expr(
                        arg_syntax,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    )
                };
                analyzed_args.push(arg);
            }
            let callee = Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Builtin(builtin_name.clone()),
                ty: Type::Unknown,
                const_value: Some(Value::Builtin(builtin_name.clone())),
                resolved_to: None,
            };
            let (ty, const_value, resolved_to) = evaluate_builtin_call(
                &callee,
                &analyzed_args,
                &current_module_key(heads),
                current_container_id,
                heads,
                module_registry,
                &mut self.diagnostics,
            );
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(Box::new(callee), analyzed_args),
                ty,
                const_value,
                resolved_to,
            });
        }
        let (proc, resolved_to) = find_method_proc_head(
            &base,
            &member_name.name,
            current_proc_decl_id,
            &current_module_key(heads),
            decl_table,
            module_registry,
            heads,
        )?;
        let first_param = proc.params.first()?;
        let receiver = self.method_receiver_expr(
            expr_id,
            base_syntax,
            &base,
            &first_param.binding.ty,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        )?;

        if proc.params.len() != arg_syntaxes.len() + 1 {
            self.diagnostics.push(Diagnostic::error(
                format!(
                    "method `{}` expects {} arguments but got {}",
                    proc.name,
                    proc.params.len() - 1,
                    arg_syntaxes.len()
                ),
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
                        resolved_to: Some(resolved_to.clone()),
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
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                )?
            } else {
                self.analyze_expr(
                    arg_syntax,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    current_proc_decl_id,
                    env,
                )
            };
            args.push(self.contextualize_expr_type(arg, &param.binding.ty));
        }

        let callee = Expr {
            expr_id,
            span: member_name.span,
            kind: ExprKind::Name(member_name.name.clone()),
            ty: Type::Unknown,
            const_value: None,
            resolved_to: Some(resolved_to.clone()),
        };
        let (ty, resolved_to) = if let Some(resolved_call) = resolve_direct_call(
            &callee,
            &args,
            decl_table,
            heads,
            module_registry,
            &current_module_key(heads),
            &mut self.diagnostics,
        ) {
            if let Some(specialization_use) = resolved_call.specialization_use {
                self.specialization_uses.push(specialization_use);
            }
            (resolved_call.ty, resolved_call.resolved_to)
        } else {
            (proc.return_type.clone(), Some(resolved_to.clone()))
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn analyze_container_member_call(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        member_name: &syntax::NameExprSyntax,
        arg_syntaxes: &[syntax::ExprSyntax],
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let analyzed_base = self.analyze_expr(
            base_syntax,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        );
        let base = if can_resolve_container_member(&analyzed_base)
            || matches!(analyzed_base.ty, Type::Aggregate(_))
        {
            analyzed_base
        } else {
            self.analyze_type_argument_expr(
                base_syntax,
                current_container_id,
                heads,
                decl_table,
                module_registry,
            )?
        };
        if !can_resolve_container_member(&base) {
            return None;
        }

        let (ty, const_value, resolved_to) = resolve_container_member(
            &base,
            &member_name.name,
            member_name.span,
            &current_module_key(heads),
            decl_table,
            module_registry,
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

        let called_proc =
            find_called_proc_head(&callee, heads, module_registry, &current_module_key(heads));
        let mut args = arg_syntaxes
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                if matches!(
                    called_proc.and_then(|proc| proc.params.get(index)),
                    Some(param) if param.mode == ParamMode::Comptime && param.binding.ty == Type::Type
                ) && let Some(type_expr) = self.analyze_type_argument_expr(
                    arg,
                    current_container_id,
                    heads,
                    decl_table,
                    module_registry,
                ) {
                    type_expr
                } else {
                    self.analyze_expr(
                        arg,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    )
                }
            })
            .collect::<Vec<_>>();
        if let Some(proc) = called_proc {
            for (arg, param) in args.iter_mut().zip(&proc.params) {
                let expr = std::mem::replace(
                    arg,
                    Expr {
                        expr_id,
                        span: arg.span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    },
                );
                *arg = self.contextualize_expr_type(expr, &param.binding.ty);
            }
            let (ty, resolved_to) = if !proc.comptime
                && proc
                    .params
                    .iter()
                    .any(|param| param.mode == ParamMode::Comptime)
            {
                if let Some(resolved_call) = resolve_direct_call(
                    &callee,
                    &args,
                    decl_table,
                    heads,
                    module_registry,
                    &current_module_key(heads),
                    &mut self.diagnostics,
                ) {
                    if let Some(specialization_use) = resolved_call.specialization_use {
                        self.specialization_uses.push(specialization_use);
                    }
                    (resolved_call.ty, resolved_call.resolved_to)
                } else {
                    (proc.return_type.clone(), callee.resolved_to.clone())
                }
            } else {
                (proc.return_type.clone(), callee.resolved_to.clone())
            };
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(Box::new(callee), args),
                ty,
                const_value: None,
                resolved_to,
            });
        }
        if let Some(extern_ty) = extern_proc_type(&callee).cloned() {
            let Type::Proc {
                params,
                return_type,
            } = extern_ty
            else {
                panic!("extern proc value must carry proc type");
            };
            for (arg, param) in args.iter_mut().zip(params.iter()) {
                let expr = std::mem::replace(
                    arg,
                    Expr {
                        expr_id,
                        span: arg.span,
                        kind: ExprKind::OptionNone,
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    },
                );
                *arg = self.contextualize_expr_type(expr, &param.ty);
            }
            return Some(Expr {
                expr_id,
                span: member_name.span,
                kind: ExprKind::Call(Box::new(callee), args),
                ty: return_type.as_ref().clone(),
                const_value: None,
                resolved_to: None,
            });
        }

        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn method_receiver_expr(
        &mut self,
        expr_id: ExprId,
        base_syntax: &syntax::ExprSyntax,
        base: &Expr,
        expected_ty: &Type,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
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
        let receiver = self.analyze_expr(
            &receiver_syntax,
            struct_table,
            decl_table,
            heads,
            module_registry,
            current_container_id,
            current_proc_decl_id,
            env,
        );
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
