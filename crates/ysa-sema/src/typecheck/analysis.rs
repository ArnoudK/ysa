use super::type_lowering::{
    lower_type_expr_argument_in_body, lower_type_expr_argument_with_module,
    lower_type_in_scope_with_module, resolve_type_in_scope_with_module, unknown_type_name_in_scope,
};
use super::{
    Analyzer, Arc, BinaryOp, Block, BodyAnalysisCtx, ConstAnalysisResult, ConstDecl, ConstHead,
    DeclHead, DeclTable, Diagnostic, Expr, ExprAnalysisCtx, ExprFact, ExprId, ExprKind, ModuleId,
    ModuleRegistry, ProcBodyAnalysisContext, ProcBodyResult, ProcDecl, ProcHead, ScopeStack, Span,
    StructTable, Type, Value, block_guarantees_exit, calls, current_module_key, integer_bit_width,
    proc_is_runtime_lowerable, syntax, syntax_expr_span, type_mismatch_guidance,
    types_compatible_with_value, wrap_expr_for_expected_type,
};

/// Public analyze proc body semantic operation.
#[must_use]
pub fn analyze_proc_body(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    heads: &[DeclHead],
    local_module_id: ModuleId,
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let local_module = current_module_key(heads);
    analyze_proc_body_with_context(
        proc,
        head,
        struct_table,
        heads,
        ProcBodyAnalysisContext {
            decl_table,
            module: &local_module,
            module_id: local_module_id,
            lexical_container: head.container_id,
            container: head.container_id,
        },
        module_registry,
    )
}

/// Analyzes a procedure body with an explicit lexical module and owning container context.
#[must_use]
pub fn analyze_proc_body_with_context(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
    struct_table: &StructTable,
    heads: &[DeclHead],
    analysis: ProcBodyAnalysisContext<'_>,
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let mut analyzer = Analyzer {
        comptime: head.comptime,
        ..Analyzer::default()
    };
    let mut env = ScopeStack::new();

    for param in &head.params {
        env.insert(
            &param.binding.name,
            param.name.span,
            param.binding.ty.clone(),
            param.binding.mutable,
            param.binding.mutable,
            None,
        );
    }
    report_unknown_header_types(proc, heads, analysis, module_registry, &env, &mut analyzer);

    let body = analyzer.analyze_block(
        &proc.body,
        &BodyAnalysisCtx {
            struct_table,
            decl_table: analysis.decl_table,
            heads,
            local_module: analysis.module,
            local_module_id: analysis.module_id,
            module_registry,
            return_type: &head.return_type,
            give_type: None,
            loop_depth: 0,
            lexical_container_id: analysis.lexical_container,
            current_container_id: analysis.container,
            current_proc: Some(head),
            runtime_lowerable: proc_is_runtime_lowerable(head),
            in_defer: false,
        },
        &mut env,
    );
    super::void_values::check_void_values(&body, &mut analyzer.diagnostics);
    if head.return_type != Type::Unit && !block_guarantees_exit(&body, struct_table) {
        analyzer.diagnostics.push(Diagnostic::missing_return(
            head.return_type.display(),
            Some(proc.name_span),
        ));
    }
    ProcBodyResult {
        proc: Arc::new(ProcDecl::from_head_with_body(head, body)),
        expr_facts: analyzer.expr_facts,
        specialization_uses: analyzer.specialization_uses,
        diagnostics: analyzer.diagnostics,
    }
}

/// Reports a parameter or return type that names no visible type. Such a type
/// resolves to nothing, so a procedure that nothing calls would otherwise
/// compile. A header may name the procedure's own type parameters, which
/// `params` holds.
fn report_unknown_header_types(
    proc: &syntax::ProcSyntax,
    heads: &[DeclHead],
    analysis: ProcBodyAnalysisContext<'_>,
    module_registry: &ModuleRegistry,
    params: &ScopeStack,
    analyzer: &mut Analyzer,
) {
    let header_types = proc
        .params
        .iter()
        .map(|param| &param.ty)
        .chain(proc.return_type.as_ref());
    for ty in header_types {
        if let Some((name, span)) = unknown_type_name_in_scope(
            ty,
            analysis.lexical_container,
            heads,
            analysis.decl_table,
            analysis.module,
            module_registry,
            params,
        ) {
            analyzer
                .diagnostics
                .push(Diagnostic::unknown_type(name, span));
        }
    }
}

pub(super) fn empty_proc_decl_from_head(head: &ProcHead) -> ProcDecl {
    ProcDecl::from_head_with_body(
        head,
        Block {
            statements: Vec::new(),
        },
    )
}

/// Analyzes a constant. `analysis` names the module its names resolve in: the
/// constant's own, or for a generated constant the module that generated it.
pub(super) fn analyze_const_decl(
    item: &syntax::ConstSyntax,
    head: &ConstHead,
    struct_table: &StructTable,
    heads: &[DeclHead],
    analysis: ProcBodyAnalysisContext<'_>,
    module_registry: &ModuleRegistry,
) -> ConstAnalysisResult {
    let mut analyzer = Analyzer::default();
    let env = ScopeStack::new();
    let expr_ctx = ExprAnalysisCtx {
        struct_table,
        decl_table: analysis.decl_table,
        heads,
        local_module: analysis.module,
        local_module_id: analysis.module_id,
        module_registry,
        lexical_container_id: analysis.lexical_container,
        current_container_id: analysis.container,
        current_proc: None,
        return_type: &Type::Unknown,
        runtime_lowerable: false,
        in_defer: false,
    };
    let declared_type = item.ty.as_ref().map(|ty| {
        lower_type_in_scope_with_module(
            ty,
            analysis.lexical_container,
            heads,
            analysis.decl_table,
            analysis.module,
            module_registry,
        )
    });
    let mut value = analyzer.analyze_expr(&item.value, &expr_ctx, &env);
    if let Some(declared_type) = &declared_type {
        value = analyzer.contextualize_expr_type(value, declared_type);
        if value.ty != Type::Unknown
            && *declared_type != Type::Unknown
            && !types_compatible_with_value(declared_type, &value.ty, value.const_value.as_ref())
        {
            let (expected, actual) = Type::display_mismatch(declared_type, &value.ty);
            analyzer.diagnostics.push(Diagnostic::binding_type_mismatch(
                head.name.to_string(),
                expected,
                actual,
                type_mismatch_guidance(declared_type, &value.ty, value.const_value.as_ref()),
                Some(value.span),
            ));
        }
    } else if let Some(suggested) = value.ty.untyped_sequence_suggestion() {
        analyzer.diagnostics.push(Diagnostic::untyped_sequence(
            head.name.to_string(),
            value.ty.display(),
            suggested.display(),
            Some(head.source_name.span),
        ));
    }
    if declared_type.is_none()
        && value.const_value.is_none()
        && let Some(mut ty) = lower_type_expr_argument_with_module(
            &item.value,
            analysis.lexical_container,
            heads,
            analysis.decl_table,
            analysis.module,
            module_registry,
        )
    {
        resolve_type_in_scope_with_module(
            &mut ty,
            analysis.lexical_container,
            heads,
            analysis.decl_table,
            analysis.module,
            module_registry,
        );
        value.ty = Type::Type;
        value.const_value = Some(Value::Type(ty));
    }
    if value.const_value.is_none() && value.ty != Type::Unknown {
        analyzer
            .diagnostics
            .push(Diagnostic::const_requires_comptime_value(
                head.name.clone(),
                Some(head.source_name.span),
            ));
    }
    ConstAnalysisResult {
        decl: ConstDecl {
            decl_id: head.decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            source_name: head.source_name,
            name: head.name.clone(),
            visibility: head.visibility,
            note: head.note.clone(),
            ty: match (declared_type, &value.ty) {
                (Some(declared_type), _) if declared_type != Type::Unknown => declared_type,
                (_, Type::ConstFloat) => Type::F64,
                _ => value.ty.clone(),
            },
            value,
        },
        diagnostics: analyzer.diagnostics,
    }
}

impl Analyzer {
    pub(super) fn contextualize_expr_type(&mut self, mut expr: Expr, expected: &Type) -> Expr {
        // The compile-time interpreter stores sequences as owned values, with no
        // runtime pointer or backing-storage lifetime. Use ordinary element checking.
        if self.comptime
            && let Type::Slice {
                element,
                mutable: false,
                zero_terminated: false,
            } = expected
            && let ExprKind::ArrayValueLiteral(values) = &mut expr.kind
        {
            for value in values.iter_mut() {
                let original =
                    std::mem::replace(value, calls::placeholder_expr(value.expr_id, value.span));
                *value = self.contextualize_expr_type(original, element);
            }
            if values.iter().all(|value| {
                types_compatible_with_value(element, &value.ty, value.const_value.as_ref())
            }) {
                expr.ty = expected.clone();
                self.update_expr_type_fact(&expr);
                return expr;
            }
        }
        if expr.ty == Type::ConstInt
            && let ExprKind::Binary(_, BinaryOp::BitShl | BinaryOp::BitShr, rhs) = &expr.kind
            && let Some(Value::Int(count)) = rhs.const_value.as_ref()
            && let Some(width) = integer_bit_width(expected)
            && (*count < 0 || u64::try_from(*count).map_or(true, |count| count >= u64::from(width)))
        {
            self.diagnostics.push(Diagnostic::invalid_shift_count(
                *count,
                width,
                Some(expr.span),
            ));
            expr.ty = Type::Unknown;
            expr.const_value = None;
            return expr;
        }
        if expr.ty != Type::Unknown
            && expr.ty != *expected
            && let Some(wrapped) = wrap_expr_for_expected_type(&expr, expected)
        {
            expr = wrapped;
            self.update_expr_type_fact(&expr);
            return expr;
        }
        if expr.ty != Type::Unknown
            && expr.ty != *expected
            && types_compatible_with_value(expected, &expr.ty, expr.const_value.as_ref())
        {
            expr.ty = contextualized_compatible_type(expected, &expr.ty);
            self.update_expr_type_fact(&expr);
        }
        expr
    }

    fn update_expr_type_fact(&mut self, expr: &Expr) {
        if let Some(fact) = self
            .expr_facts
            .iter_mut()
            .rev()
            .find(|fact| fact.expr_id == expr.expr_id)
        {
            fact.ty = expr.ty.clone();
        }
    }

    pub(super) fn alloc_expr_id(&mut self) -> ExprId {
        let id = self.next_expr_id;
        self.next_expr_id += 1;
        ExprId(id)
    }

    pub(super) fn finish_expr(&mut self, expr: Expr) -> Expr {
        self.expr_facts.push(ExprFact {
            expr_id: expr.expr_id,
            span: expression_reference_span(&expr),
            ty: expr.ty.clone(),
            const_value: expr.const_value.clone(),
            resolved_to: expr.resolved_to.clone(),
        });
        expr
    }

    pub(super) fn analyze_type_argument_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Option<Expr> {
        let mut ty = lower_type_expr_argument_in_body(expr, ctx, env)?;
        resolve_type_in_scope_with_module(
            &mut ty,
            ctx.current_container_id,
            ctx.heads,
            ctx.decl_table,
            ctx.local_module,
            ctx.module_registry,
        );
        let expr_id = self.alloc_expr_id();
        Some(self.finish_expr(Expr {
            expr_id,
            span: syntax_expr_span(expr),
            kind: ExprKind::Builtin(syntax::BuiltinKind::InternalTypeArg),
            ty: Type::Type,
            const_value: Some(Value::Type(ty)),
            resolved_to: None,
        }))
    }

    pub(super) fn diagnose_runtime_only_value_use(
        &mut self,
        ty: &Type,
        span: Span,
        message: &str,
        ctx: &BodyAnalysisCtx<'_>,
    ) {
        if !ctx.runtime_lowerable || !ty.is_compile_time_only() {
            return;
        }

        self.diagnostics.push(Diagnostic::runtime_only_value_use(
            message,
            ty.display(),
            Some(span),
        ));
    }
}

fn contextualized_compatible_type(expected: &Type, actual: &Type) -> Type {
    match (expected, actual) {
        (
            Type::Slice {
                element,
                zero_terminated,
                mutable,
            },
            Type::Slice {
                element: actual_element,
                ..
            },
        ) => Type::Slice {
            element: Arc::new(contextualized_compatible_type(element, actual_element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        (
            Type::UnknownArray {
                element,
                zero_terminated,
                mutable,
            },
            Type::UnknownArray {
                element: actual_element,
                ..
            },
        ) => Type::UnknownArray {
            element: Arc::new(contextualized_compatible_type(element, actual_element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        (
            Type::Pointer { pointee, mutable },
            Type::Pointer {
                pointee: actual_pointee,
                ..
            },
        ) => Type::Pointer {
            pointee: Arc::new(contextualized_compatible_type(pointee, actual_pointee)),
            mutable: *mutable,
        },
        (Type::Option(inner), Type::Option(actual_inner)) => Type::Option(Arc::new(
            contextualized_compatible_type(inner, actual_inner),
        )),
        (
            Type::ErrorUnion { error, payload },
            Type::ErrorUnion {
                error: actual_error,
                payload: actual_payload,
            },
        ) => Type::ErrorUnion {
            error: Arc::new(contextualized_compatible_type(error, actual_error)),
            payload: Arc::new(contextualized_compatible_type(payload, actual_payload)),
        },
        _ => expected.clone(),
    }
}

// IDE facts identify the referenced token; MIR retains the full expression span.
fn expression_reference_span(expr: &Expr) -> Span {
    match &expr.kind {
        ExprKind::Call(callee, _) => expression_reference_span(callee),
        ExprKind::Field(_, field) => {
            Span::new(expr.span.end.saturating_sub(field.len()), expr.span.end)
        }
        _ => expr.span,
    }
}
