use super::{
    Analyzer, Binding, Block, BodyAnalysisCtx, Diagnostic, ExprKind, ForSource, ForStmt, HashSet,
    MatchArm, MatchPattern, PatternCoverage, ScopeStack, Span, Stmt, Type, Value, WhileStmt,
    analyze_match_pattern, expr_is_place, expr_place_is_mutable, lower_type_in_body,
    resolve_for_range_type, statement_guarantees_exit, syntax, syntax_expr_span, syntax_type_span,
    type_mismatch_guidance, types_compatible_with_value, unknown_type_name_in_body,
};
use crate::{AsmDirection, AsmOperand, AsmStmt};

impl Analyzer {
    pub(super) fn analyze_block(
        &mut self,
        block: &syntax::BlockSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Block {
        let mut statements = Vec::new();
        let mut reachable = true;

        for statement in &block.statements {
            if !reachable {
                self.diagnostics
                    .push(Diagnostic::unreachable_code(Some(syntax_statement_span(
                        statement,
                    ))));
            }
            let statement_start = statements.len();
            match statement {
                syntax::StmtSyntax::Binding(statement) => {
                    statements.push(self.analyze_binding_statement(statement, ctx, env));
                }
                syntax::StmtSyntax::Assign(statement) => {
                    statements.push(self.analyze_assignment_statement(statement, ctx, env));
                }
                syntax::StmtSyntax::Match(statement) => {
                    statements.push(self.analyze_match_statement(statement, ctx, env));
                }
                syntax::StmtSyntax::For(statement) => {
                    statements.push(self.analyze_for_statement(statement, ctx, env));
                }
                syntax::StmtSyntax::While(statement) => {
                    statements.push(self.analyze_while_statement(statement, ctx, env));
                }
                syntax::StmtSyntax::Asm(asm) => {
                    statements.push(self.analyze_asm_statement(asm, ctx, env));
                }
                syntax::StmtSyntax::Defer {
                    block, error_only, ..
                } => {
                    statements.push(self.analyze_defer_statement(block, *error_only, ctx, env));
                }
                syntax::StmtSyntax::Break { label, span } => {
                    self.check_loop_jump("break", label.as_ref(), *span, ctx);
                    statements.push(Stmt::Break {
                        label: label.clone(),
                        span: *span,
                    });
                }
                syntax::StmtSyntax::Continue { label, span } => {
                    self.check_loop_jump("continue", label.as_ref(), *span, ctx);
                    statements.push(Stmt::Continue {
                        label: label.clone(),
                        span: *span,
                    });
                }
                syntax::StmtSyntax::Give { value, span } => {
                    statements.push(self.analyze_give_statement(value.as_ref(), *span, ctx, env));
                }
                syntax::StmtSyntax::Return { value: expr, span } => {
                    statements.push(self.analyze_return_statement(expr.as_ref(), *span, ctx, env));
                }
                syntax::StmtSyntax::Discard { value, .. } => {
                    statements.push(self.analyze_discard_statement(value, ctx, env));
                }
                syntax::StmtSyntax::Expr(expr) => {
                    statements.push(self.analyze_expression_statement(expr, ctx, env));
                }
            }
            if reachable
                && statements[statement_start..]
                    .last()
                    .is_some_and(|statement| statement_guarantees_exit(statement, ctx.struct_table))
            {
                reachable = false;
            }
        }

        Block { statements }
    }

    /// Lowers a binding's type annotation, reporting a name in it that names
    /// no visible type instead of carrying an unresolved type forward.
    fn lower_annotation(
        &mut self,
        ty: &syntax::TypeSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Type {
        let ctx = ctx.expr();
        if let Some((name, span)) = unknown_type_name_in_body(ty, &ctx, env) {
            self.diagnostics.push(Diagnostic::unknown_type(name, span));
            return Type::Unknown;
        }
        lower_type_in_body(ty, &ctx, env)
    }

    fn analyze_binding_statement(
        &mut self,
        statement: &syntax::BindingSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Stmt {
        let mut value = self.analyze_expr(&statement.value, &ctx.expr(), env);
        if ctx.runtime_lowerable && matches!(value.kind, ExprKind::StructTypeLiteral(_)) {
            self.diagnostics.push(Diagnostic::local_struct_type(
                statement.name.clone(),
                value.span,
            ));
        }
        if matches!(value.const_value, Some(Value::Type(_))) && !value.ty.is_compile_time_only() {
            // A struct's name has the struct as its expression type, but a
            // constant that names a type is a compile-time type alias.
            value.ty = Type::Type;
        }
        let explicit_type = statement
            .ty
            .as_ref()
            .map_or(Type::Unknown, |ty| self.lower_annotation(ty, ctx, env));
        if explicit_type.contains_invalid_atomic_storage() {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@atomic",
                    "an integer, boolean, or pointer type",
                    statement.ty.as_ref().map(syntax_type_span),
                ));
        }
        let binding_type = if explicit_type == Type::Unknown {
            if statement.ty.is_none()
                && ctx.runtime_lowerable
                && let Some(suggested) = value.ty.untyped_sequence_suggestion()
            {
                self.diagnostics.push(Diagnostic::untyped_sequence(
                    statement.name.clone(),
                    value.ty.display(),
                    suggested.display(),
                    Some(statement.name_span),
                ));
            }
            match value.ty {
                Type::ConstFloat => Type::F64,
                _ => value.ty.clone(),
            }
        } else {
            explicit_type
        };
        let value = self.contextualize_expr_type(value, &binding_type);
        if value.ty != Type::Unknown
            && !types_compatible_with_value(&binding_type, &value.ty, value.const_value.as_ref())
        {
            let (expected, actual) = Type::display_mismatch(&binding_type, &value.ty);
            self.diagnostics.push(Diagnostic::binding_type_mismatch(
                statement.name.clone(),
                expected,
                actual,
                type_mismatch_guidance(&binding_type, &value.ty, value.const_value.as_ref()),
                Some(value.span),
            ));
        }
        let binding = Binding {
            name: statement.name.clone(),
            definition_span: statement.name_span,
            note: statement.note.clone(),
            ty: binding_type.clone(),
            reassignable: statement.reassignable,
            mutable: statement.mutable,
        };
        let binding_const_value = if binding.reassignable || binding.mutable {
            None
        } else {
            value.const_value.clone()
        };
        env.insert(
            &binding.name,
            binding.definition_span,
            binding_type,
            binding.reassignable,
            binding.mutable,
            binding_const_value,
        );
        Stmt::Bind {
            span: statement.name_span,
            binding,
            value: Box::new(value),
        }
    }

    fn analyze_assignment_statement(
        &mut self,
        statement: &syntax::AssignSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Stmt {
        let target = self.analyze_place(&statement.target, &ctx.expr(), env);
        let value = self.analyze_expr(&statement.value, &ctx.expr(), env);
        let value = self.contextualize_expr_type(value, &target.ty);
        if target.ty != Type::Unknown
            && value.ty != Type::Unknown
            && !types_compatible_with_value(&target.ty, &value.ty, value.const_value.as_ref())
        {
            let (expected, actual) = Type::display_mismatch(&target.ty, &value.ty);
            self.diagnostics.push(Diagnostic::assignment_type_mismatch(
                expected,
                actual,
                type_mismatch_guidance(&target.ty, &value.ty, value.const_value.as_ref()),
                Some(value.span),
            ));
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
        Stmt::Assign {
            span: statement.target.root_span,
            target: Box::new(target),
            value,
        }
    }

    fn analyze_match_statement(
        &mut self,
        statement: &syntax::MatchSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Stmt {
        let span = syntax_expr_span(&statement.value);
        let value = self.analyze_expr(&statement.value, &ctx.expr(), env);
        self.diagnose_runtime_only_value_use(
            &value.ty,
            span,
            "`match` requires a runtime value",
            ctx,
        );
        let mut coverage = MatchCoverageState::default();
        let mut arms = Vec::with_capacity(statement.arms.len());
        for arm in &statement.arms {
            let pattern = analyze_match_pattern(
                &arm.pattern,
                &value.ty,
                ctx.struct_table,
                &mut self.diagnostics,
            );
            if arm.guard.is_none() {
                coverage.record(&pattern, &mut self.diagnostics);
            }
            env.push_scope();
            let mut bindings = Vec::new();
            collect_pattern_bindings(&pattern, &mut bindings);
            let mut binding_names = HashSet::new();
            for binding in bindings {
                if !binding_names.insert(binding.name.as_str()) {
                    self.diagnostics.push(Diagnostic::duplicate_pattern_binding(
                        &binding.name,
                        Some(binding.definition_span),
                    ));
                    continue;
                }
                env.insert(
                    &binding.name,
                    binding.definition_span,
                    binding.ty.clone(),
                    false,
                    false,
                    None,
                );
            }
            let guard = arm.guard.as_ref().map(|guard| {
                let guard = self.analyze_expr(guard, &ctx.expr(), env);
                if guard.ty != Type::Bool && guard.ty != Type::Unknown {
                    self.diagnostics.push(Diagnostic::match_guard_type_mismatch(
                        guard.ty.display(),
                        Some(guard.span),
                    ));
                }
                guard
            });
            let block = self.analyze_block(&arm.block, ctx, env);
            env.pop_scope();
            arms.push(MatchArm {
                pattern,
                guard,
                block,
            });
        }
        if !coverage.covers(&value.ty, ctx.struct_table) {
            self.diagnostics
                .push(Diagnostic::non_exhaustive_match(Some(span)));
        }
        Stmt::Match { span, value, arms }
    }

    fn analyze_for_statement(
        &mut self,
        statement: &syntax::ForSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Stmt {
        let span = for_source_span(&statement.source);
        let (source, bindings) = self.analyze_for_source(statement, span, ctx, env);
        env.push_scope();
        for binding in &bindings {
            env.insert(
                &binding.name,
                binding.definition_span,
                binding.ty.clone(),
                false,
                false,
                None,
            );
        }
        self.loop_labels.push(statement.label.clone());
        let body = self.analyze_block(
            &statement.body,
            &BodyAnalysisCtx {
                loop_depth: ctx.loop_depth + 1,
                ..*ctx
            },
            env,
        );
        self.loop_labels.pop();
        env.pop_scope();
        Stmt::For(ForStmt {
            span,
            label: statement.label.clone(),
            source,
            bindings,
            body,
        })
    }

    fn analyze_while_statement(
        &mut self,
        statement: &syntax::WhileSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Stmt {
        let span = syntax_expr_span(&statement.condition);
        let condition = self.analyze_expr(&statement.condition, &ctx.expr(), env);
        self.diagnose_runtime_only_value_use(
            &condition.ty,
            span,
            "`while` requires a runtime condition",
            ctx,
        );
        if !matches!(condition.ty, Type::Bool | Type::Unknown) {
            self.diagnostics
                .push(Diagnostic::while_condition_type_mismatch(
                    condition.ty.display(),
                    Some(span),
                ));
        }
        env.push_scope();
        self.loop_labels.push(statement.label.clone());
        let body = self.analyze_block(
            &statement.body,
            &BodyAnalysisCtx {
                loop_depth: ctx.loop_depth + 1,
                ..*ctx
            },
            env,
        );
        self.loop_labels.pop();
        env.pop_scope();
        Stmt::While(WhileStmt {
            span,
            label: statement.label.clone(),
            condition,
            body,
        })
    }

    fn analyze_asm_statement(
        &mut self,
        asm: &syntax::AsmStatementSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Stmt {
        let template = asm.template_lines.join("\n");
        if template.trim().is_empty() {
            self.diagnostics.push(Diagnostic::invalid_asm(
                "the assembly template must not be empty",
                Some(asm.template_span),
            ));
        }
        let mut operands = Vec::with_capacity(asm.operands.len());
        for operand in &asm.operands {
            let value = self.analyze_expr(&operand.value, &ctx.expr(), env);
            let direction = match operand.direction {
                syntax::AsmOperandDirection::In => crate::AsmDirection::In,
                syntax::AsmOperandDirection::Out => crate::AsmDirection::Out,
                syntax::AsmOperandDirection::InOut => crate::AsmDirection::InOut,
            };
            let writes = !matches!(direction, AsmDirection::In);
            if writes && !expr_is_place(&value) {
                self.diagnostics.push(Diagnostic::invalid_asm(
                    format!(
                        "`{}` operands must bind an lvalue to store into",
                        operand.direction.direction_name()
                    ),
                    Some(value.span),
                ));
                continue;
            }
            if writes && !expr_place_is_mutable(&value, ctx.struct_table, env) {
                self.diagnostics.push(Diagnostic::invalid_asm(
                    format!(
                        "`{}` operand target must be mutable",
                        operand.direction.direction_name()
                    ),
                    Some(value.span),
                ));
                continue;
            }
            let value = self.contextualize_expr_type(value, &Type::U64);
            if !asm_operand_type_supported(&value.ty) {
                self.diagnostics.push(Diagnostic::invalid_asm(
                    format!(
                        "operands must be pointer-width scalars, found `{}`",
                        value.ty.display()
                    ),
                    Some(value.span),
                ));
                continue;
            }
            if operand.register.is_empty()
                || !operand
                    .register
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric())
            {
                self.diagnostics.push(Diagnostic::invalid_asm(
                    format!(
                        "register name `{}` is not a valid register",
                        operand.register
                    ),
                    Some(operand.register_span),
                ));
                continue;
            }
            operands.push(AsmOperand {
                direction,
                register: operand.register.clone(),
                register_span: operand.register_span,
                value,
            });
        }
        for (clobber, clobber_span) in &asm.clobbers {
            let recognized = matches!(clobber.as_str(), "memory")
                || (!clobber.is_empty()
                    && clobber.bytes().all(|byte| byte.is_ascii_alphanumeric()));
            if !recognized {
                self.diagnostics.push(Diagnostic::invalid_asm(
                    format!("clobber `{clobber}` is not a valid register or `memory`"),
                    Some(*clobber_span),
                ));
            }
        }
        Stmt::Asm(Box::new(AsmStmt {
            template: template.clone(),
            template_span: asm.template_span,
            operands,
            clobbers: asm.clobbers.iter().map(|(name, _)| name.clone()).collect(),
            noreturn: asm.noreturn,
            contract: asm.contract,
            span: asm.span,
        }))
    }

    /// Cleanup runs on every exit, so it cannot jump out of itself. Loops,
    /// labels, and `catch` blocks inside it are its own and may be targeted.
    fn analyze_defer_statement(
        &mut self,
        block: &syntax::BlockSyntax,
        error_only: bool,
        ctx: &BodyAnalysisCtx<'_>,
        env: &mut ScopeStack,
    ) -> Stmt {
        env.push_scope();
        let defer_ctx = BodyAnalysisCtx {
            in_defer: true,
            loop_depth: 0,
            give_type: None,
            ..*ctx
        };
        let outer_labels = std::mem::take(&mut self.loop_labels);
        let block = self.analyze_block(block, &defer_ctx, env);
        self.loop_labels = outer_labels;
        env.pop_scope();
        Stmt::Defer { block, error_only }
    }

    /// Checks that `break` or `continue` has a loop to target, inside the
    /// enclosing cleanup block when there is one.
    fn check_loop_jump(
        &mut self,
        keyword: &str,
        label: Option<&(String, Span)>,
        span: Span,
        ctx: &BodyAnalysisCtx<'_>,
    ) {
        if ctx.loop_depth == 0 {
            self.diagnostics.push(match (ctx.in_defer, keyword) {
                (true, _) => Diagnostic::control_flow_in_defer(keyword, Some(span)),
                (false, "break") => Diagnostic::break_outside_loop(Some(span)),
                (false, _) => Diagnostic::continue_outside_loop(Some(span)),
            });
        }
        if let Some((name, label_span)) = label {
            self.validate_loop_label(name, label_span);
        }
    }

    fn validate_loop_label(&mut self, name: &str, span: &Span) {
        let known = self
            .loop_labels
            .iter()
            .rev()
            .filter_map(Option::as_ref)
            .map(|(label_name, _)| label_name.clone())
            .collect::<Vec<_>>();
        if !known.iter().any(|label_name| label_name == name) {
            self.diagnostics
                .push(Diagnostic::unknown_loop_label(name, &known, Some(*span)));
        }
    }

    fn analyze_give_statement(
        &mut self,
        syntax: Option<&syntax::ExprSyntax>,
        give_span: Span,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Stmt {
        let expr = syntax.map(|syntax| self.analyze_expr(syntax, &ctx.expr(), env));
        let span = expr.as_ref().map_or(give_span, |expr| expr.span);
        let Some(give_type) = ctx.give_type else {
            self.diagnostics.push(if ctx.in_defer {
                Diagnostic::control_flow_in_defer("give", Some(span))
            } else {
                Diagnostic::give_outside_catch(Some(span))
            });
            return Stmt::Give { span, value: expr };
        };
        let expr = expr.map(|expr| self.contextualize_expr_type(expr, give_type));
        let actual = expr.as_ref().map_or(Type::Unit, |expr| expr.ty.clone());
        if actual != Type::Unknown
            && !types_compatible_with_value(
                give_type,
                &actual,
                expr.as_ref().and_then(|expr| expr.const_value.as_ref()),
            )
        {
            let guidance = type_mismatch_guidance(
                give_type,
                &actual,
                expr.as_ref().and_then(|expr| expr.const_value.as_ref()),
            );
            let (expected, actual) = Type::display_mismatch(give_type, &actual);
            self.diagnostics
                .push(Diagnostic::give_type_mismatch_with_guidance(
                    expected,
                    actual,
                    guidance,
                    Some(span),
                ));
        }
        Stmt::Give { span, value: expr }
    }

    fn analyze_return_statement(
        &mut self,
        syntax: Option<&syntax::ExprSyntax>,
        return_span: Span,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Stmt {
        if ctx.in_defer {
            self.diagnostics.push(Diagnostic::control_flow_in_defer(
                "return",
                Some(return_span),
            ));
        }
        let expr = syntax.map(|syntax| {
            let expr = self.analyze_expr(syntax, &ctx.expr(), env);
            self.contextualize_expr_type(expr, ctx.return_type)
        });
        let actual = expr.as_ref().map_or(Type::Unit, |expr| expr.ty.clone());
        if actual != Type::Unknown
            && !types_compatible_with_value(
                ctx.return_type,
                &actual,
                expr.as_ref().and_then(|expr| expr.const_value.as_ref()),
            )
        {
            let guidance = type_mismatch_guidance(
                ctx.return_type,
                &actual,
                expr.as_ref().and_then(|expr| expr.const_value.as_ref()),
            );
            let (expected, actual) = Type::display_mismatch(ctx.return_type, &actual);
            self.diagnostics
                .push(Diagnostic::return_type_mismatch_with_guidance(
                    expected,
                    actual,
                    guidance,
                    expr.as_ref().map(|expr| expr.span),
                ));
        }
        if let Some(expr) = expr.as_ref() {
            self.validate_return_value(expr, ctx);
        }
        Stmt::Return {
            span: Some(expr.as_ref().map_or(return_span, |expr| expr.span)),
            value: expr,
        }
    }

    fn validate_return_value(&mut self, expr: &super::Expr, ctx: &BodyAnalysisCtx<'_>) {
        self.diagnose_runtime_only_value_use(
            &expr.ty,
            expr.span,
            "returned values must be runtime-lowerable",
            ctx,
        );
    }

    fn analyze_discard_statement(
        &mut self,
        syntax: &syntax::ExprSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Stmt {
        let expr = self.analyze_expr(syntax, &ctx.expr(), env);
        self.diagnose_unhandled_error_union(&expr);
        self.diagnose_runtime_only_value_use(
            &expr.ty,
            expr.span,
            "discarded expressions must be runtime-lowerable",
            ctx,
        );
        Stmt::Discard(expr)
    }

    fn analyze_expression_statement(
        &mut self,
        syntax: &syntax::ExprSyntax,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Stmt {
        let expr = self.analyze_expr(syntax, &ctx.expr(), env);
        if !self.diagnose_unhandled_error_union(&expr)
            && !matches!(expr.ty, Type::Unit | Type::Unknown)
        {
            self.diagnostics.push(Diagnostic::discarded_value(
                expr.ty.display(),
                Some(expr.span),
            ));
        }
        self.diagnose_runtime_only_value_use(
            &expr.ty,
            expr.span,
            "expression statements must be runtime-lowerable",
            ctx,
        );
        Stmt::Expr(expr)
    }

    fn diagnose_unhandled_error_union(&mut self, expr: &super::Expr) -> bool {
        if !matches!(expr.ty, Type::ErrorUnion { .. }) {
            return false;
        }
        self.diagnostics
            .push(Diagnostic::unhandled_error_union_expression(
                expr.ty.display(),
                Some(expr.span),
            ));
        true
    }

    fn analyze_for_source(
        &mut self,
        statement: &syntax::ForSyntax,
        span: Span,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> (ForSource, Vec<Binding>) {
        match &statement.source {
            syntax::ForSourceSyntax::Expr(expr) => {
                self.analyze_slice_for_source(expr, &statement.bindings, span, ctx, env)
            }
            syntax::ForSourceSyntax::Range {
                start,
                end,
                inclusive,
            } => self.analyze_range_for_source(
                (start, end, *inclusive),
                &statement.bindings,
                span,
                ctx,
                env,
            ),
        }
    }

    fn analyze_slice_for_source(
        &mut self,
        expr: &syntax::ExprSyntax,
        syntax_bindings: &[syntax::ForBindingSyntax],
        span: Span,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> (ForSource, Vec<Binding>) {
        let value = self.analyze_expr(expr, &ctx.expr(), env);
        self.diagnose_runtime_only_value_use(
            &value.ty,
            syntax_expr_span(expr),
            "`for` requires a runtime source",
            ctx,
        );
        let (element_ty, validate_bindings) = match &value.ty {
            Type::Slice { element, .. } => (element.as_ref().clone(), true),
            Type::Unknown => (Type::Unknown, false),
            other => {
                self.diagnostics
                    .push(Diagnostic::invalid_for_source(other.display(), Some(span)));
                (Type::Unknown, false)
            }
        };
        let bindings = if validate_bindings {
            match syntax_bindings {
                [item] => vec![for_binding(item, element_ty.clone())],
                [index, item] => vec![
                    for_binding(index, Type::U64),
                    for_binding(item, element_ty.clone()),
                ],
                _ => {
                    self.diagnostics.push(Diagnostic::invalid_for_binding_count(
                        ysa_diagnostics::ForSourceKind::Slice,
                        Some(span),
                    ));
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        (
            ForSource::Slice {
                value: Box::new(value),
                element_ty,
            },
            bindings,
        )
    }

    fn analyze_range_for_source(
        &mut self,
        range: (&syntax::ExprSyntax, &syntax::ExprSyntax, bool),
        syntax_bindings: &[syntax::ForBindingSyntax],
        span: Span,
        ctx: &BodyAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> (ForSource, Vec<Binding>) {
        let (start, end, inclusive) = range;
        let start = self.analyze_expr(start, &ctx.expr(), env);
        let end = self.analyze_expr(end, &ctx.expr(), env);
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
        let range_ty = resolve_for_range_type(&start, &end, &mut self.diagnostics, span);
        if syntax_bindings.len() != 1 {
            self.diagnostics.push(Diagnostic::invalid_for_binding_count(
                ysa_diagnostics::ForSourceKind::Range,
                Some(span),
            ));
        }
        let bindings = syntax_bindings
            .first()
            .map(|binding| vec![for_binding(binding, range_ty.clone())])
            .unwrap_or_default();
        (
            ForSource::Range {
                start: Box::new(start),
                end: Box::new(end),
                inclusive,
                ty: range_ty,
            },
            bindings,
        )
    }
}

fn for_binding(binding: &syntax::ForBindingSyntax, ty: Type) -> Binding {
    Binding {
        name: binding.name.clone(),
        definition_span: binding.span,
        note: None,
        ty,
        reassignable: false,
        mutable: false,
    }
}

fn for_source_span(source: &syntax::ForSourceSyntax) -> Span {
    match source {
        syntax::ForSourceSyntax::Expr(expr) => syntax_expr_span(expr),
        syntax::ForSourceSyntax::Range { start, .. } => syntax_expr_span(start),
    }
}

const MATCH_WILDCARD: u8 = 1;
const MATCH_TRUE: u8 = 2;
const MATCH_FALSE: u8 = 4;
const MATCH_NONE: u8 = 8;
const MATCH_SOME: u8 = 16;

#[derive(Default)]
struct MatchCoverageState {
    flags: u8,
    tag_variants: HashSet<String>,
    ints: HashSet<i64>,
    strings: HashSet<String>,
    int_ranges: Vec<(i64, i64)>,
}

impl MatchCoverageState {
    fn record(&mut self, pattern: &MatchPattern, diagnostics: &mut Vec<Diagnostic>) {
        if self.flags & MATCH_WILDCARD != 0 {
            diagnostics.push(Diagnostic::unreachable_match_arm(
                "a previous `_` arm already matches every value",
                Some(match_pattern_span(pattern)),
            ));
            return;
        }
        if let Some((name, span)) = self.record_pattern(pattern, diagnostics) {
            diagnostics.push(Diagnostic::duplicate_match_arm(name, Some(span)));
        }
    }

    fn record_pattern(
        &mut self,
        pattern: &MatchPattern,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<(String, Span)> {
        match pattern {
            MatchPattern::Wildcard(span) => self
                .record_flag(MATCH_WILDCARD)
                .then_some(("_".into(), *span)),
            MatchPattern::Binding(binding) => self
                .record_flag(MATCH_WILDCARD)
                .then_some((binding.name.clone(), binding.definition_span)),
            MatchPattern::Bool(true, span) => self
                .record_flag(MATCH_TRUE)
                .then_some(("true".into(), *span)),
            MatchPattern::Bool(false, span) => self
                .record_flag(MATCH_FALSE)
                .then_some(("false".into(), *span)),
            MatchPattern::OptionNone(span) => self
                .record_flag(MATCH_NONE)
                .then_some(("None".into(), *span)),
            MatchPattern::OptionSome { payload, span } => {
                if pattern_is_irrefutable(payload) {
                    self.record_flag(MATCH_SOME)
                        .then_some(("Some(...)".into(), *span))
                } else {
                    None
                }
            }
            MatchPattern::TagVariant {
                name,
                payload,
                span,
            } => {
                if payload
                    .as_deref()
                    .is_some_and(|payload| !pattern_is_irrefutable(payload))
                    || self.tag_variants.insert(name.clone())
                {
                    None
                } else {
                    Some((format!(".{name}"), *span))
                }
            }
            MatchPattern::Int(value, span) => self.record_int(*value, *span, diagnostics),
            MatchPattern::IntRange {
                start,
                end,
                inclusive,
                span,
            } => {
                let covered_end = if *inclusive {
                    *end
                } else {
                    end.saturating_sub(1)
                };
                if self
                    .int_ranges
                    .iter()
                    .any(|(seen_start, seen_end)| *seen_start <= *start && *seen_end >= covered_end)
                {
                    diagnostics.push(Diagnostic::unreachable_match_arm(
                        "a previous integer range already covers this range",
                        Some(*span),
                    ));
                } else {
                    self.int_ranges.push((*start, covered_end));
                }
                None
            }
            MatchPattern::String(value, span) => {
                if self.strings.insert(value.clone()) {
                    None
                } else {
                    Some((format!("\"{value}\""), *span))
                }
            }
            MatchPattern::Struct { fields, span } => {
                if fields
                    .iter()
                    .all(|field| pattern_is_irrefutable(&field.pattern))
                {
                    self.record_flag(MATCH_WILDCARD)
                        .then_some(("{...}".into(), *span))
                } else {
                    None
                }
            }
        }
    }

    fn record_int(
        &mut self,
        value: i64,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Option<(String, Span)> {
        if self
            .int_ranges
            .iter()
            .any(|(start, end)| *start <= value && value <= *end)
        {
            diagnostics.push(Diagnostic::unreachable_match_arm(
                "a previous integer range already includes this value",
                Some(span),
            ));
            return None;
        }
        (!self.ints.insert(value)).then(|| (value.to_string(), span))
    }

    fn record_flag(&mut self, flag: u8) -> bool {
        let duplicate = self.flags & flag != 0;
        self.flags |= flag;
        duplicate
    }

    fn covers(&self, value_ty: &Type, struct_table: &super::StructTable) -> bool {
        PatternCoverage {
            saw_wildcard: self.flags & MATCH_WILDCARD != 0,
            saw_true: self.flags & MATCH_TRUE != 0,
            saw_false: self.flags & MATCH_FALSE != 0,
            saw_option_none: self.flags & MATCH_NONE != 0,
            saw_option_some: self.flags & MATCH_SOME != 0,
            seen_tag_variants: &self.tag_variants,
        }
        .covers(value_ty, struct_table)
    }
}

fn pattern_is_irrefutable(pattern: &MatchPattern) -> bool {
    match pattern {
        MatchPattern::Wildcard(_) | MatchPattern::Binding(_) => true,
        MatchPattern::Struct { fields, .. } => fields
            .iter()
            .all(|field| pattern_is_irrefutable(&field.pattern)),
        MatchPattern::Int(_, _)
        | MatchPattern::IntRange { .. }
        | MatchPattern::Bool(_, _)
        | MatchPattern::String(_, _)
        | MatchPattern::TagVariant { .. }
        | MatchPattern::OptionNone(_)
        | MatchPattern::OptionSome { .. } => false,
    }
}

fn match_pattern_span(pattern: &MatchPattern) -> Span {
    match pattern {
        MatchPattern::Binding(binding) => binding.definition_span,
        MatchPattern::Wildcard(span)
        | MatchPattern::Int(_, span)
        | MatchPattern::Bool(_, span)
        | MatchPattern::String(_, span)
        | MatchPattern::OptionNone(span)
        | MatchPattern::OptionSome { span, .. }
        | MatchPattern::TagVariant { span, .. }
        | MatchPattern::Struct { span, .. }
        | MatchPattern::IntRange { span, .. } => *span,
    }
}

fn collect_pattern_bindings<'a>(pattern: &'a MatchPattern, bindings: &mut Vec<&'a Binding>) {
    match pattern {
        MatchPattern::Binding(binding) => bindings.push(binding.as_ref()),
        MatchPattern::OptionSome { payload, .. } => {
            collect_pattern_bindings(payload, bindings);
        }
        MatchPattern::TagVariant {
            payload: Some(payload),
            ..
        } => collect_pattern_bindings(payload, bindings),
        MatchPattern::Struct { fields, .. } => {
            for field in fields {
                collect_pattern_bindings(&field.pattern, bindings);
            }
        }
        MatchPattern::Wildcard(_)
        | MatchPattern::Int(_, _)
        | MatchPattern::IntRange { .. }
        | MatchPattern::Bool(_, _)
        | MatchPattern::String(_, _)
        | MatchPattern::TagVariant { payload: None, .. }
        | MatchPattern::OptionNone(_) => {}
    }
}

fn syntax_statement_span(statement: &syntax::StmtSyntax) -> Span {
    match statement {
        syntax::StmtSyntax::Binding(binding) => binding.name_span,
        syntax::StmtSyntax::Assign(assign) => assign.target.root_span,
        syntax::StmtSyntax::Match(match_stmt) => syntax_expr_span(&match_stmt.value),
        syntax::StmtSyntax::For(for_stmt) => match &for_stmt.source {
            syntax::ForSourceSyntax::Expr(expr) => syntax_expr_span(expr),
            syntax::ForSourceSyntax::Range { start, .. } => syntax_expr_span(start),
        },
        syntax::StmtSyntax::While(while_stmt) => syntax_expr_span(&while_stmt.condition),
        syntax::StmtSyntax::Asm(asm) => asm.span,
        syntax::StmtSyntax::Defer { span, .. }
        | syntax::StmtSyntax::Break { span, .. }
        | syntax::StmtSyntax::Continue { span, .. }
        | syntax::StmtSyntax::Give { span, .. }
        | syntax::StmtSyntax::Return { span, .. }
        | syntax::StmtSyntax::Discard { span, .. } => *span,
        syntax::StmtSyntax::Expr(expr) => syntax_expr_span(expr),
    }
}

/// Returns whether a type can occupy one general-purpose register.
fn asm_operand_type_supported(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Bool
            | Type::I64
            | Type::U64
            | Type::USize
            | Type::ISize
            | Type::ConstInt
            | Type::Pointer { .. }
            | Type::UnknownArray { .. }
    )
}
