use super::*;

impl Analyzer {
    pub(super) fn analyze_block(
        &mut self,
        block: &syntax::BlockSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Block {
        let mut statements = Vec::new();

        for statement in &block.statements {
            match statement {
                syntax::StmtSyntax::Binding(statement) => {
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let explicit_type = statement
                        .ty
                        .as_ref()
                        .map(|ty| {
                            lower_type_in_scope(
                                ty,
                                ctx.current_container_id,
                                ctx.heads,
                                ctx.decl_table,
                                ctx.module_registry,
                            )
                        })
                        .unwrap_or(Type::Unknown);
                    let binding_type = if explicit_type == Type::Unknown {
                        match value.ty {
                            Type::ConstFloat => Type::F64,
                            _ => value.ty.clone(),
                        }
                    } else {
                        explicit_type
                    };
                    let value = self.contextualize_expr_type(value, &binding_type);
                    if value.ty != Type::Unknown
                        && !types_compatible_with_value(
                            &binding_type,
                            &value.ty,
                            value.const_value.as_ref(),
                        )
                    {
                        let message = error_union_message(
                            &binding_type,
                            &value.ty,
                            nullable_to_nonnullable_message(
                                &binding_type,
                                &value.ty,
                                format!(
                                    "Binding `{}` expects `{}`. Found `{}` instead.",
                                    statement.name,
                                    binding_type.display(),
                                    value.ty.display()
                                ),
                            ),
                        );
                        self.diagnostics
                            .push(Diagnostic::error(message, Some(value.span)));
                    }
                    let binding = Binding {
                        name: statement.name.clone(),
                        definition_span: statement.name_span,
                        note: statement.note.clone(),
                        ty: binding_type.clone(),
                        reassignable: statement.reassignable,
                        mutable: statement.mutable,
                    };
                    env.insert(
                        binding.name.clone(),
                        BindingInfo {
                            ty: binding_type,
                            reassignable: binding.reassignable,
                            mutable: binding.mutable,
                            const_value: value.const_value.clone(),
                            definition_span: binding.definition_span,
                        },
                    );
                    statements.push(Stmt::Bind {
                        span: statement.name_span,
                        binding,
                        value,
                    });
                }
                syntax::StmtSyntax::Assign(statement) => {
                    let target = self.analyze_place(
                        &statement.target,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let value = self.contextualize_expr_type(value, &target.ty);
                    if target.ty != Type::Unknown
                        && value.ty != Type::Unknown
                        && !types_compatible_with_value(
                            &target.ty,
                            &value.ty,
                            value.const_value.as_ref(),
                        )
                    {
                        let message = error_union_message(
                            &target.ty,
                            &value.ty,
                            nullable_to_nonnullable_message(
                                &target.ty,
                                &value.ty,
                                format!(
                                    "Cannot assign `{}` to `{}`.",
                                    value.ty.display(),
                                    target.ty.display()
                                ),
                            ),
                        );
                        self.diagnostics
                            .push(Diagnostic::error(message, Some(value.span)));
                    }
                    self.diagnose_runtime_only_value_use(
                        &target.ty,
                        statement.target.root_span,
                        "assignment targets must be runtime-lowerable",
                        ctx,
                    );
                    self.diagnose_runtime_only_value_use(
                        &value.ty,
                        value.span,
                        "assigned values must be runtime-lowerable",
                        ctx,
                    );
                    statements.push(Stmt::Assign {
                        span: statement.target.root_span,
                        target,
                        value,
                    });
                }
                syntax::StmtSyntax::Match(statement) => {
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    self.diagnose_runtime_only_value_use(
                        &value.ty,
                        syntax_expr_span(&statement.value),
                        "`match` requires a runtime value",
                        ctx,
                    );
                    let mut arms = Vec::new();
                    let mut saw_wildcard = false;
                    let mut saw_true = false;
                    let mut saw_false = false;
                    let mut saw_option_none = false;
                    let mut saw_option_some = false;
                    let mut seen_tag_variants = HashSet::new();
                    for arm in &statement.arms {
                        let pattern = analyze_match_pattern(
                            &arm.pattern,
                            &value.ty,
                            ctx.struct_table,
                            &mut self.diagnostics,
                        );
                        match &pattern {
                            MatchPattern::Wildcard(span) => {
                                if saw_wildcard {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `_` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_wildcard = true;
                            }
                            MatchPattern::Bool(true, span) => {
                                if saw_true {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `true` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_true = true;
                            }
                            MatchPattern::Bool(false, span) => {
                                if saw_false {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `false` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_false = true;
                            }
                            MatchPattern::OptionNone(span) => {
                                if saw_option_none {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `None` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_option_none = true;
                            }
                            MatchPattern::OptionSome { span, .. } => {
                                if saw_option_some {
                                    self.diagnostics.push(Diagnostic::error(
                                        "duplicate `Some(...)` match arm",
                                        Some(*span),
                                    ));
                                }
                                saw_option_some = true;
                            }
                            MatchPattern::TagVariant { name, span, .. } => {
                                if !seen_tag_variants.insert(name.clone()) {
                                    self.diagnostics.push(Diagnostic::error(
                                        format!("duplicate `.{name}` match arm"),
                                        Some(*span),
                                    ));
                                }
                            }
                            MatchPattern::Int(_, _) | MatchPattern::String(_, _) => {}
                        }
                        env.push_scope();
                        if let MatchPattern::OptionSome {
                            binding: Some(binding),
                            ..
                        } = &pattern
                        {
                            env.insert(
                                binding.name.clone(),
                                BindingInfo {
                                    ty: binding.ty.clone(),
                                    reassignable: false,
                                    mutable: false,
                                    const_value: None,
                                    definition_span: binding.definition_span,
                                },
                            );
                        }
                        if let MatchPattern::TagVariant {
                            binding: Some(binding),
                            ..
                        } = &pattern
                        {
                            env.insert(
                                binding.name.clone(),
                                BindingInfo {
                                    ty: binding.ty.clone(),
                                    reassignable: false,
                                    mutable: false,
                                    const_value: None,
                                    definition_span: binding.definition_span,
                                },
                            );
                        }
                        let block = self.analyze_block(&arm.block, ctx, env);
                        env.pop_scope();
                        arms.push(MatchArm { pattern, block });
                    }
                    if !patterns_cover_type(
                        &value.ty,
                        saw_wildcard,
                        saw_true,
                        saw_false,
                        saw_option_none,
                        saw_option_some,
                        &seen_tag_variants,
                        ctx.struct_table,
                    ) {
                        self.diagnostics.push(Diagnostic::error(
                            "match must include `_` or be exhaustive for `bool`, `?T`, `Error!T`, or `tag`",
                            Some(syntax_expr_span(&statement.value)),
                        ));
                    }
                    statements.push(Stmt::Match {
                        span: syntax_expr_span(&statement.value),
                        value,
                        arms,
                    });
                }
                syntax::StmtSyntax::For(statement) => {
                    let span = match &statement.source {
                        syntax::ForSourceSyntax::Expr(expr) => syntax_expr_span(expr),
                        syntax::ForSourceSyntax::Range { start, .. } => syntax_expr_span(start),
                    };
                    let (source, bindings) = match &statement.source {
                        syntax::ForSourceSyntax::Expr(expr) => {
                            let value = self.analyze_expr(
                                expr,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
                                ctx.current_proc_decl_id,
                                env,
                            );
                            self.diagnose_runtime_only_value_use(
                                &value.ty,
                                syntax_expr_span(expr),
                                "`for` requires a runtime source",
                                ctx,
                            );
                            let value_ty = value.ty.clone();
                            match value_ty {
                                Type::Slice { element, .. } => {
                                    let element_ty = (*element).clone();
                                    let bindings = match statement.bindings.as_slice() {
                                        [item] => vec![Binding {
                                            name: item.name.clone(),
                                            definition_span: item.span,
                                            note: None,
                                            ty: element_ty.clone(),
                                            reassignable: false,
                                            mutable: false,
                                        }],
                                        [index, item] => vec![
                                            Binding {
                                                name: index.name.clone(),
                                                definition_span: index.span,
                                                note: None,
                                                ty: Type::U64,
                                                reassignable: false,
                                                mutable: false,
                                            },
                                            Binding {
                                                name: item.name.clone(),
                                                definition_span: item.span,
                                                note: None,
                                                ty: element_ty.clone(),
                                                reassignable: false,
                                                mutable: false,
                                            },
                                        ],
                                        _ => {
                                            self.diagnostics.push(Diagnostic::error(
                                                "slice `for` expects `|item|` or `|index, item|`",
                                                Some(span),
                                            ));
                                            Vec::new()
                                        }
                                    };
                                    (ForSource::Slice { value, element_ty }, bindings)
                                }
                                Type::Unknown => (
                                    ForSource::Slice {
                                        value,
                                        element_ty: Type::Unknown,
                                    },
                                    Vec::new(),
                                ),
                                other => {
                                    self.diagnostics.push(Diagnostic::error(
                                        format!(
                                            "`for` only accepts slices or ranges, got `{}`",
                                            other.display()
                                        ),
                                        Some(span),
                                    ));
                                    (
                                        ForSource::Slice {
                                            value,
                                            element_ty: Type::Unknown,
                                        },
                                        Vec::new(),
                                    )
                                }
                            }
                        }
                        syntax::ForSourceSyntax::Range {
                            start,
                            end,
                            inclusive,
                        } => {
                            let start = self.analyze_expr(
                                start,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
                                ctx.current_proc_decl_id,
                                env,
                            );
                            let end = self.analyze_expr(
                                end,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
                                ctx.current_proc_decl_id,
                                env,
                            );
                            self.diagnose_runtime_only_value_use(
                                &start.ty,
                                start.span,
                                "`for` range start must be runtime-lowerable",
                                ctx,
                            );
                            self.diagnose_runtime_only_value_use(
                                &end.ty,
                                end.span,
                                "`for` range end must be runtime-lowerable",
                                ctx,
                            );
                            let range_ty =
                                resolve_for_range_type(&start, &end, &mut self.diagnostics, span);
                            if statement.bindings.len() != 1 {
                                self.diagnostics.push(Diagnostic::error(
                                    "range `for` expects exactly one binding",
                                    Some(span),
                                ));
                            }
                            let bindings = statement
                                .bindings
                                .first()
                                .map(|binding| {
                                    vec![Binding {
                                        name: binding.name.clone(),
                                        definition_span: binding.span,
                                        note: None,
                                        ty: range_ty.clone(),
                                        reassignable: false,
                                        mutable: false,
                                    }]
                                })
                                .unwrap_or_default();
                            (
                                ForSource::Range {
                                    start,
                                    end,
                                    inclusive: *inclusive,
                                    ty: range_ty,
                                },
                                bindings,
                            )
                        }
                    };

                    env.push_scope();
                    for binding in &bindings {
                        env.insert(
                            binding.name.clone(),
                            BindingInfo {
                                ty: binding.ty.clone(),
                                reassignable: false,
                                mutable: false,
                                const_value: None,
                                definition_span: binding.definition_span,
                            },
                        );
                    }
                    let body_ctx = BodyAnalysisCtx {
                        loop_depth: ctx.loop_depth + 1,
                        ..*ctx
                    };
                    let body = self.analyze_block(&statement.body, &body_ctx, env);
                    env.pop_scope();

                    statements.push(Stmt::For(ForStmt {
                        span,
                        source,
                        bindings,
                        body,
                    }));
                }
                syntax::StmtSyntax::While(statement) => {
                    let condition = self.analyze_expr(
                        &statement.condition,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    self.diagnose_runtime_only_value_use(
                        &condition.ty,
                        syntax_expr_span(&statement.condition),
                        "`while` requires a runtime condition",
                        ctx,
                    );
                    if condition.ty != Type::Bool && condition.ty != Type::Unknown {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "`while` condition must be `bool`, got `{}`",
                                condition.ty.display()
                            ),
                            Some(syntax_expr_span(&statement.condition)),
                        ));
                    }
                    env.push_scope();
                    let body_ctx = BodyAnalysisCtx {
                        loop_depth: ctx.loop_depth + 1,
                        ..*ctx
                    };
                    let body = self.analyze_block(&statement.body, &body_ctx, env);
                    env.pop_scope();
                    statements.push(Stmt::While(WhileStmt {
                        span: syntax_expr_span(&statement.condition),
                        condition,
                        body,
                    }));
                }
                syntax::StmtSyntax::Defer(block) => {
                    env.push_scope();
                    let block = self.analyze_block(block, ctx, env);
                    env.pop_scope();
                    statements.push(Stmt::Defer(block));
                }
                syntax::StmtSyntax::Break(span) => {
                    if ctx.loop_depth == 0 {
                        self.diagnostics.push(Diagnostic::error(
                            "`break` is only valid inside loops",
                            Some(*span),
                        ));
                    }
                    statements.push(Stmt::Break { span: *span });
                }
                syntax::StmtSyntax::Continue(span) => {
                    if ctx.loop_depth == 0 {
                        self.diagnostics.push(Diagnostic::error(
                            "`continue` is only valid inside loops",
                            Some(*span),
                        ));
                    }
                    statements.push(Stmt::Continue { span: *span });
                }
                syntax::StmtSyntax::Give(expr) => {
                    let expr = self.analyze_expr(
                        expr,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    let Some(give_type) = ctx.give_type else {
                        self.diagnostics.push(Diagnostic::error(
                            "`give` is only valid inside `catch` blocks",
                            Some(expr.span),
                        ));
                        statements.push(Stmt::Expr(expr));
                        continue;
                    };
                    let expr = self.contextualize_expr_type(expr, give_type);
                    if expr.ty != Type::Unknown
                        && !types_compatible_with_value(
                            give_type,
                            &expr.ty,
                            expr.const_value.as_ref(),
                        )
                    {
                        self.diagnostics.push(Diagnostic::error(
                            error_union_message(
                                give_type,
                                &expr.ty,
                                format!(
                                    "`give` expects `{}`. Found `{}` instead.",
                                    give_type.display(),
                                    expr.ty.display()
                                ),
                            ),
                            Some(expr.span),
                        ));
                    }
                    statements.push(Stmt::Give {
                        span: expr.span,
                        value: expr,
                    });
                }
                syntax::StmtSyntax::Return(expr) => {
                    let expr = expr.as_ref().map(|expr| {
                        let expr = self.analyze_expr(
                            expr,
                            ctx.struct_table,
                            ctx.decl_table,
                            ctx.heads,
                            ctx.module_registry,
                            ctx.current_container_id,
                            ctx.current_proc_decl_id,
                            env,
                        );
                        self.contextualize_expr_type(expr, ctx.return_type)
                    });
                    let actual = expr
                        .as_ref()
                        .map(|expr| expr.ty.clone())
                        .unwrap_or(Type::Unit);
                    if actual != Type::Unknown
                        && !types_compatible_with_value(
                            ctx.return_type,
                            &actual,
                            expr.as_ref().and_then(|expr| expr.const_value.as_ref()),
                        )
                    {
                        let message = error_union_message(
                            ctx.return_type,
                            &actual,
                            nullable_to_nonnullable_message(
                                ctx.return_type,
                                &actual,
                                format!(
                                    "Return type mismatch. Expected `{}`. Found `{}` instead.",
                                    ctx.return_type.display(),
                                    actual.display()
                                ),
                            ),
                        );
                        self.diagnostics.push(Diagnostic::error(
                            message,
                            expr.as_ref().map(|expr| expr.span),
                        ));
                    }
                    if let Some(expr) = expr.as_ref() {
                        if module_type_contains_allocator(&expr.ty, AllocatorKind::Stack) {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "cannot return `{}`-allocated reference values",
                                    AllocatorKind::Stack.display()
                                ),
                                Some(expr.span),
                            ));
                        }
                        self.diagnose_runtime_only_value_use(
                            &expr.ty,
                            expr.span,
                            "returned values must be runtime-lowerable",
                            ctx,
                        );
                    }
                    statements.push(Stmt::Return {
                        span: expr.as_ref().map(|expr| expr.span),
                        value: expr,
                    });
                }
                syntax::StmtSyntax::Expr(expr) => {
                    let expr = self.analyze_expr(
                        expr,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        ctx.current_proc_decl_id,
                        env,
                    );
                    if matches!(expr.ty, Type::ErrorUnion { .. }) {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "unhandled `{}`; use `try`, `catch`, or `match`",
                                expr.ty.display()
                            ),
                            Some(expr.span),
                        ));
                    }
                    self.diagnose_runtime_only_value_use(
                        &expr.ty,
                        expr.span,
                        "expression statements must be runtime-lowerable",
                        ctx,
                    );
                    statements.push(Stmt::Expr(expr));
                }
            }
        }

        Block { statements }
    }
}
