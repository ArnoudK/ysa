use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

use crate::{
    builtins::resolve_import_target,
    comptime::format_comptime_arg_syntax,
    decls::collect_proc_syntaxes,
    elaboration::elaborated_containers,
    layout::{
        collect_struct_table_from_heads, elaborated_head_refs, validate_struct_layouts_from_heads,
    },
    *,
};

#[derive(Clone, Debug)]
struct BindingInfo {
    ty: Type,
    mutable: bool,
    const_value: Option<Value>,
    definition_span: Span,
}

struct ScopeStack {
    scopes: Vec<HashMap<String, BindingInfo>>,
}

#[derive(Default)]
struct Analyzer {
    next_expr_id: u32,
    expr_facts: Vec<ExprFact>,
    diagnostics: Vec<Diagnostic>,
}

struct BodyAnalysisCtx<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    heads: &'a [&'a DeclHead],
    module_registry: &'a ModuleRegistry,
    return_type: &'a Type,
    current_container_id: ContainerId,
    runtime_lowerable: bool,
}

pub fn typecheck_elaborated_module(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    let heads = elaborated_head_refs(elaborated);
    let mut diagnostics = validate_struct_layouts_from_heads(heads.iter().copied());
    let struct_table = collect_struct_table_from_heads(heads.iter().copied());
    let decl_table = collect_decl_table(heads.iter().copied());
    let proc_syntaxes = collect_proc_syntaxes(syntax_module);
    let mut decls = Vec::with_capacity(heads.len());
    let mut proc_index = 0usize;

    for head in &heads {
        match *head {
            DeclHead::Struct(item) => decls.push(Decl::Struct(item.clone())),
            DeclHead::Proc(head) => {
                let Some(proc_syntax) = proc_syntaxes.get(proc_index) else {
                    decls.push(Decl::Proc(ProcDecl {
                        decl_id: head.decl_id,
                        container_id: head.container_id,
                        canonical_path: head.canonical_path.clone(),
                        name: head.name.clone(),
                        definition_span: head.definition_span,
                        note: head.note.clone(),
                        comptime: head.comptime,
                        params: head.params.clone(),
                        return_type: head.return_type.clone(),
                        body: Block {
                            statements: Vec::new(),
                        },
                    }));
                    continue;
                };
                proc_index += 1;
                let ProcBodyResult {
                    proc,
                    diagnostics: body_diagnostics,
                    ..
                } = analyze_proc_body(
                    proc_syntax,
                    head,
                    &struct_table,
                    &decl_table,
                    &heads,
                    module_registry,
                );
                diagnostics.extend(body_diagnostics);
                decls.push(Decl::Proc(proc));
            }
        }
    }

    TypedModule {
        module: SemanticModule {
            module_id: elaborated.module_id,
            module_key: elaborated.module_key.clone(),
            canonical_path: elaborated.canonical_path.clone(),
            root_container: elaborated.root_container,
            package: elaborated.package.clone(),
            containers: elaborated_containers(elaborated),
            decls,
        },
        diagnostics,
    }
}

pub fn analyze_proc_body(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let mut analyzer = Analyzer::default();
    let mut env = ScopeStack::new();

    for param in &head.params {
        env.insert(
            param.binding.name.clone(),
            BindingInfo {
                ty: param.binding.ty.clone(),
                mutable: param.binding.mutable,
                const_value: None,
                definition_span: param.binding.definition_span,
            },
        );
    }

    let body = analyzer.analyze_block(
        &proc.body,
        &BodyAnalysisCtx {
            struct_table,
            decl_table,
            heads,
            module_registry,
            return_type: &head.return_type,
            current_container_id: head.container_id,
            runtime_lowerable: proc_is_runtime_lowerable(head),
        },
        &mut env,
    );
    ProcBodyResult {
        proc: ProcDecl {
            decl_id: head.decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            name: head.name.clone(),
            definition_span: head.definition_span,
            note: head.note.clone(),
            params: head.params.clone(),
            comptime: head.comptime,
            return_type: head.return_type.clone(),
            body,
        },
        expr_facts: analyzer.expr_facts,
        diagnostics: analyzer.diagnostics,
    }
}

pub fn collect_type_references(
    module: &syntax::ModuleSyntax,
    struct_table: &StructTable,
) -> Vec<TypeReference> {
    let mut refs = Vec::new();

    for item in &module.items {
        match item {
            syntax::ItemSyntax::Struct(item) => {
                collect_type_references_from_struct_members(&item.members, struct_table, &mut refs);
            }
            syntax::ItemSyntax::Proc(item) => {
                for param in &item.params {
                    if let Some(reference) = resolve_type_reference(&param.ty, struct_table) {
                        refs.push(reference);
                    }
                }
                if let Some(return_type) = &item.return_type
                    && let Some(reference) = resolve_type_reference(return_type, struct_table)
                {
                    refs.push(reference);
                }
                collect_block_type_references(&item.body, struct_table, &mut refs);
            }
        }
    }

    refs
}

fn collect_type_references_from_struct_members(
    members: &[syntax::StructMemberSyntax],
    struct_table: &StructTable,
    refs: &mut Vec<TypeReference>,
) {
    for member in members {
        match member {
            syntax::StructMemberSyntax::Field(field) => {
                if let Some(reference) = resolve_type_reference(&field.ty, struct_table) {
                    refs.push(reference);
                }
            }
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Struct(item)) => {
                collect_type_references_from_struct_members(&item.members, struct_table, refs);
            }
            syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Proc(item)) => {
                for param in &item.params {
                    if let Some(reference) = resolve_type_reference(&param.ty, struct_table) {
                        refs.push(reference);
                    }
                }
                if let Some(return_type) = &item.return_type
                    && let Some(reference) = resolve_type_reference(return_type, struct_table)
                {
                    refs.push(reference);
                }
                collect_block_type_references(&item.body, struct_table, refs);
            }
        }
    }
}

impl Analyzer {
    fn analyze_block(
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
                        env,
                    );
                    let explicit_type = statement
                        .ty
                        .as_ref()
                        .map(lower_type)
                        .unwrap_or(Type::Unknown);
                    let binding_type = if explicit_type == Type::Unknown {
                        value.ty.clone()
                    } else {
                        explicit_type
                    };
                    if value.ty != Type::Unknown
                        && !types_compatible_with_value(
                            &binding_type,
                            &value.ty,
                            value.const_value.as_ref(),
                        )
                    {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "binding `{}` expects `{}` but got `{}`",
                                statement.name,
                                binding_type.display(),
                                value.ty.display()
                            ),
                            None,
                        ));
                    }
                    let binding = Binding {
                        name: statement.name.clone(),
                        definition_span: statement.name_span,
                        note: statement.note.clone(),
                        ty: binding_type.clone(),
                        mutable: statement.mutable,
                    };
                    env.insert(
                        binding.name.clone(),
                        BindingInfo {
                            ty: binding_type,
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
                    let target = self.analyze_place(&statement.target, ctx.struct_table, env);
                    let value = self.analyze_expr(
                        &statement.value,
                        ctx.struct_table,
                        ctx.decl_table,
                        ctx.heads,
                        ctx.module_registry,
                        ctx.current_container_id,
                        env,
                    );
                    if target.ty != Type::Unknown
                        && value.ty != Type::Unknown
                        && !types_compatible_with_value(
                            &target.ty,
                            &value.ty,
                            value.const_value.as_ref(),
                        )
                    {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "cannot assign `{}` to `{}`",
                                value.ty.display(),
                                target.ty.display()
                            ),
                            None,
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
                    for arm in &statement.arms {
                        let pattern =
                            analyze_match_pattern(&arm.pattern, &value.ty, &mut self.diagnostics);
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
                            MatchPattern::Int(_, _) | MatchPattern::String(_, _) => {}
                        }
                        env.push_scope();
                        let block = self.analyze_block(&arm.block, ctx, env);
                        env.pop_scope();
                        arms.push(MatchArm { pattern, block });
                    }
                    if !(saw_wildcard || matches!(value.ty, Type::Bool) && saw_true && saw_false) {
                        self.diagnostics.push(Diagnostic::error(
                            "match must include `_` or be exhaustive for `bool`",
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
                                Type::Slice(element) => {
                                    let element_ty = (*element).clone();
                                    let bindings = match statement.bindings.as_slice() {
                                        [item] => vec![Binding {
                                            name: item.name.clone(),
                                            definition_span: item.span,
                                            note: None,
                                            ty: element_ty.clone(),
                                            mutable: false,
                                        }],
                                        [index, item] => vec![
                                            Binding {
                                                name: index.name.clone(),
                                                definition_span: index.span,
                                                note: None,
                                                ty: Type::U64,
                                                mutable: false,
                                            },
                                            Binding {
                                                name: item.name.clone(),
                                                definition_span: item.span,
                                                note: None,
                                                ty: element_ty.clone(),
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
                                env,
                            );
                            let end = self.analyze_expr(
                                end,
                                ctx.struct_table,
                                ctx.decl_table,
                                ctx.heads,
                                ctx.module_registry,
                                ctx.current_container_id,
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
                                mutable: false,
                                const_value: None,
                                definition_span: binding.definition_span,
                            },
                        );
                    }
                    let body = self.analyze_block(&statement.body, ctx, env);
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
                    let body = self.analyze_block(&statement.body, ctx, env);
                    env.pop_scope();
                    statements.push(Stmt::While(WhileStmt {
                        span: syntax_expr_span(&statement.condition),
                        condition,
                        body,
                    }));
                }
                syntax::StmtSyntax::Return(expr) => {
                    let expr = expr.as_ref().map(|expr| {
                        self.analyze_expr(
                            expr,
                            ctx.struct_table,
                            ctx.decl_table,
                            ctx.heads,
                            ctx.module_registry,
                            ctx.current_container_id,
                            env,
                        )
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
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "return type mismatch: expected `{}`, got `{}`",
                                ctx.return_type.display(),
                                actual.display()
                            ),
                            None,
                        ));
                    }
                    if let Some(expr) = expr.as_ref() {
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
                        env,
                    );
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

    fn analyze_place(
        &mut self,
        place: &syntax::PlaceSyntax,
        struct_table: &StructTable,
        env: &ScopeStack,
    ) -> Place {
        let Some(binding) = env.get(&place.root) else {
            self.diagnostics.push(Diagnostic::error(
                format!("unknown binding `{}`", place.root),
                None,
            ));
            return Place {
                root: place.root.clone(),
                projections: place
                    .projections
                    .iter()
                    .map(|projection| match projection {
                        syntax::PlaceProjectionSyntax::Deref(_) => PlaceProjection::Deref,
                        syntax::PlaceProjectionSyntax::Field(field, _) => {
                            PlaceProjection::Field(field.clone())
                        }
                    })
                    .collect(),
                ty: Type::Unknown,
            };
        };

        let mut current = binding.ty.clone();
        let mut can_assign = binding.mutable;
        for projection in &place.projections {
            match projection {
                syntax::PlaceProjectionSyntax::Deref(_) => match current.clone() {
                    Type::Pointer { pointee, mutable } => {
                        current = pointee.as_ref().clone();
                        can_assign = mutable;
                    }
                    Type::Unknown => current = Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot dereference non-pointer type `{}`", other.display()),
                            None,
                        ));
                        current = Type::Unknown;
                    }
                },
                syntax::PlaceProjectionSyntax::Field(field, _) => {
                    current =
                        lookup_field_type(&current, field, struct_table, &mut self.diagnostics);
                }
            }
        }

        if !can_assign {
            self.diagnostics.push(Diagnostic::error(
                format!(
                    "cannot assign through `{}` because bindings are immutable by default; use `:=`, `: Type =`, or `mut` parameters for mutable roots",
                    place.root
                ),
                None,
            ));
        }

        Place {
            root: place.root.clone(),
            projections: place
                .projections
                .iter()
                .map(|projection| match projection {
                    syntax::PlaceProjectionSyntax::Deref(_) => PlaceProjection::Deref,
                    syntax::PlaceProjectionSyntax::Field(field, _) => {
                        PlaceProjection::Field(field.clone())
                    }
                })
                .collect(),
            ty: current,
        }
    }

    fn analyze_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        env: &ScopeStack,
    ) -> Expr {
        let expr_id = self.alloc_expr_id();
        let expr = match expr {
            syntax::ExprSyntax::Int(value) => Expr {
                expr_id,
                span: syntax_expr_span(expr),
                kind: ExprKind::Int(*value),
                ty: Type::ConstInt,
                const_value: Some(Value::Int(*value)),
                resolved_to: None,
            },
            syntax::ExprSyntax::Bool(value) => Expr {
                expr_id,
                span: syntax_expr_span(expr),
                kind: ExprKind::Bool(*value),
                ty: Type::Bool,
                const_value: Some(Value::Bool(*value)),
                resolved_to: None,
            },
            syntax::ExprSyntax::String(value, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::String(value.clone()),
                ty: Type::String,
                const_value: Some(Value::String(value.clone())),
                resolved_to: None,
            },
            syntax::ExprSyntax::StructType(fields, span) => Expr {
                expr_id,
                span: *span,
                kind: ExprKind::StructTypeLiteral(
                    fields
                        .iter()
                        .map(|field| FieldDecl {
                            name: field.name.clone(),
                            definition_span: field.name_span,
                            ty: lower_type(&field.ty),
                        })
                        .collect(),
                ),
                ty: Type::Type,
                const_value: None,
                resolved_to: None,
            },
            syntax::ExprSyntax::StructValue(ty, fields, span) => {
                let struct_ty = lower_type(ty);
                let struct_name = match &struct_ty {
                    Type::Struct(name) => Some(name.clone()),
                    Type::Unknown => None,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "struct value literals require a struct type, got `{}`",
                                other.display()
                            ),
                            Some(*span),
                        ));
                        None
                    }
                };
                let struct_info = struct_name
                    .as_ref()
                    .and_then(|name| struct_table.get(name).cloned());
                if let Some(name) = &struct_name
                    && struct_info.is_none()
                {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown struct type `{name}`"),
                        Some(*span),
                    ));
                }

                let mut seen_fields = HashSet::new();
                let mut analyzed_fields = Vec::new();
                for field in fields {
                    let value = self.analyze_expr(
                        &field.value,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        env,
                    );
                    if !seen_fields.insert(field.name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            format!("duplicate field `{}` in struct value literal", field.name),
                            Some(field.name_span),
                        ));
                    }
                    if let Some(info) = &struct_info {
                        match info.fields.get(&field.name) {
                            Some(expected_ty)
                                if value.ty != Type::Unknown
                                    && !types_compatible_with_value(
                                        expected_ty,
                                        &value.ty,
                                        value.const_value.as_ref(),
                                    ) =>
                            {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "field `{}` expects `{}` but got `{}`",
                                        field.name,
                                        expected_ty.display(),
                                        value.ty.display()
                                    ),
                                    Some(field.name_span),
                                ));
                            }
                            None => self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "struct `{}` has no field `{}`",
                                    struct_name.as_deref().unwrap_or("_"),
                                    field.name
                                ),
                                Some(field.name_span),
                            )),
                            _ => {}
                        }
                    }
                    analyzed_fields.push(FieldValueExpr {
                        name: field.name.clone(),
                        definition_span: field.name_span,
                        value,
                    });
                }
                if let Some(info) = &struct_info {
                    for field_name in info.fields.keys() {
                        if !seen_fields.contains(field_name) {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "struct value literal for `{}` is missing field `{}`",
                                    struct_name.as_deref().unwrap_or("_"),
                                    field_name
                                ),
                                Some(*span),
                            ));
                        }
                    }
                }
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::StructValueLiteral(analyzed_fields),
                    ty: struct_ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Neg(expr, span) => {
                let inner = self.analyze_expr(
                    expr,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                let (ty, const_value) = match inner.const_value {
                    Some(Value::Int(value)) => (Type::ConstInt, Some(Value::Int(-value))),
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "unary `-` currently requires an integer constant operand",
                            Some(*span),
                        ));
                        (Type::Unknown, None)
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Int(match const_value {
                        Some(Value::Int(value)) => value,
                        _ => 0,
                    }),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Name(name) => {
                let (ty, const_value, resolved_to) = env
                    .get(&name.name)
                    .map(|binding| {
                        (
                            binding.ty.clone(),
                            binding.const_value.clone(),
                            Some(Arc::new(ResolvedName {
                                name: name.name.clone(),
                                definition_module: heads
                                    .first()
                                    .map(|head| head.canonical_module_key())
                                    .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string())),
                                definition_span: binding.definition_span,
                                kind: ResolvedKind::Local,
                                canonical_path: None,
                            })),
                        )
                    })
                    .unwrap_or_else(|| {
                        decl_table
                            .get(&name.name)
                            .map(|decl| {
                                (
                                    decl.ty.clone(),
                                    None,
                                    Some(Arc::new(ResolvedName {
                                        name: name.name.clone(),
                                        definition_module: decl.canonical_path.module.clone(),
                                        definition_span: decl.definition_span,
                                        kind: ResolvedKind::Decl,
                                        canonical_path: Some(decl.canonical_path.clone()),
                                    })),
                                )
                            })
                            .unwrap_or_else(|| {
                                self.diagnostics.push(Diagnostic::error(
                                    format!("unknown binding `{}`", name.name),
                                    None,
                                ));
                                (Type::Unknown, None, None)
                            })
                    });
                Expr {
                    expr_id,
                    span: name.span,
                    kind: ExprKind::Name(name.name.clone()),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Builtin(name) => match name.name.as_str() {
                "Self" => {
                    let self_ty = heads.iter().find_map(|head| match head {
                        DeclHead::Struct(item) if item.container_id == current_container_id => {
                            Some(Type::Struct(item.name.clone()))
                        }
                        _ => None,
                    });
                    let (ty, const_value) = match self_ty {
                        Some(ty) => (Type::Type, Some(Value::Type(ty))),
                        None => {
                            self.diagnostics.push(Diagnostic::error(
                                "`@Self` is only valid inside a type container",
                                Some(name.span),
                            ));
                            (Type::Unknown, None)
                        }
                    };
                    Expr {
                        expr_id,
                        span: name.span,
                        kind: ExprKind::Builtin(name.name.clone()),
                        ty,
                        const_value,
                        resolved_to: None,
                    }
                }
                _ => Expr {
                    expr_id,
                    span: name.span,
                    kind: ExprKind::Builtin(name.name.clone()),
                    ty: Type::Unknown,
                    const_value: Some(Value::Builtin(name.name.clone())),
                    resolved_to: None,
                },
            },
            syntax::ExprSyntax::AddressOf(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                if !expr_is_place(&inner) {
                    self.diagnostics.push(Diagnostic::error(
                        "cannot take the address of a non-place expression",
                        Some(*span),
                    ));
                    return Expr {
                        expr_id,
                        span: *span,
                        kind: ExprKind::Int(0),
                        ty: Type::Unknown,
                        const_value: None,
                        resolved_to: None,
                    };
                }
                let mutable = expr_place_is_mutable(&inner, env);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::AddressOf(Box::new(inner.clone())),
                    ty: Type::Pointer {
                        pointee: Arc::new(inner.ty.clone()),
                        mutable,
                    },
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Deref(inner, span) => {
                let inner = self.analyze_expr(
                    inner,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                let ty = match &inner.ty {
                    Type::Pointer { pointee, .. } => pointee.as_ref().clone(),
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(Diagnostic::error(
                            format!("cannot dereference non-pointer type `{}`", other.display()),
                            Some(*span),
                        ));
                        Type::Unknown
                    }
                };
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Deref(Box::new(inner)),
                    ty,
                    const_value: None,
                    resolved_to: None,
                }
            }
            syntax::ExprSyntax::Field(base, field) => {
                let base = self.analyze_expr(
                    base,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                let (ty, resolved_to) = if matches!(base.ty, Type::Module(_)) {
                    resolve_container_member(
                        &base,
                        &field.name,
                        field.span,
                        decl_table,
                        heads,
                        module_registry,
                        &mut self.diagnostics,
                    )
                } else {
                    match &base.resolved_to {
                        Some(resolved)
                            if matches!(
                                resolved.kind,
                                ResolvedKind::Decl | ResolvedKind::ContainerMember
                            ) =>
                        {
                            resolve_container_member(
                                &base,
                                &field.name,
                                field.span,
                                decl_table,
                                heads,
                                module_registry,
                                &mut self.diagnostics,
                            )
                        }
                        _ => (
                            lookup_field_type(
                                &base.ty,
                                &field.name,
                                struct_table,
                                &mut self.diagnostics,
                            ),
                            None,
                        ),
                    }
                };
                Expr {
                    expr_id,
                    span: field.span,
                    kind: ExprKind::Field(Box::new(base), field.name.clone()),
                    ty,
                    const_value: None,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Call(callee, args) => {
                let callee = self.analyze_expr(
                    callee,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                let args = args
                    .iter()
                    .map(|arg| {
                        self.analyze_expr(
                            arg,
                            struct_table,
                            decl_table,
                            heads,
                            module_registry,
                            current_container_id,
                            env,
                        )
                    })
                    .collect::<Vec<_>>();
                let current_module = heads
                    .first()
                    .map(|head| head.canonical_module_key())
                    .unwrap_or_else(|| ModuleKey::Synthetic("<empty>".to_string()));
                let (ty, const_value, resolved_to) = evaluate_builtin_call(
                    &callee,
                    &args,
                    &current_module,
                    module_registry,
                    &mut self.diagnostics,
                );
                let (ty, resolved_to) = if ty == Type::Unknown && const_value.is_none() {
                    resolve_direct_call(&callee, &args, heads, &mut self.diagnostics)
                        .unwrap_or((ty, resolved_to))
                } else {
                    (ty, resolved_to)
                };
                Expr {
                    expr_id,
                    span: callee.span,
                    kind: ExprKind::Call(Box::new(callee), args),
                    ty,
                    const_value,
                    resolved_to,
                }
            }
            syntax::ExprSyntax::Binary(lhs, op, rhs, span) => {
                let lhs = self.analyze_expr(
                    lhs,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                let rhs = self.analyze_expr(
                    rhs,
                    struct_table,
                    decl_table,
                    heads,
                    module_registry,
                    current_container_id,
                    env,
                );
                let op = lower_binary_op(*op);
                let (ty, const_value) =
                    analyze_binary_expr(&lhs, op, &rhs, *span, &mut self.diagnostics);
                Expr {
                    expr_id,
                    span: *span,
                    kind: ExprKind::Binary(Box::new(lhs), op, Box::new(rhs)),
                    ty,
                    const_value,
                    resolved_to: None,
                }
            }
        };
        self.finish_expr(expr)
    }

    fn alloc_expr_id(&mut self) -> ExprId {
        let id = self.next_expr_id;
        self.next_expr_id += 1;
        ExprId(id)
    }

    fn finish_expr(&mut self, expr: Expr) -> Expr {
        self.expr_facts.push(ExprFact {
            expr_id: expr.expr_id,
            span: expr.span,
            ty: expr.ty.clone(),
            const_value: expr.const_value.clone(),
            resolved_to: expr.resolved_to.clone(),
        });
        expr
    }

    fn diagnose_runtime_only_value_use(
        &mut self,
        ty: &Type,
        span: Span,
        message: &str,
        ctx: &BodyAnalysisCtx<'_>,
    ) {
        if !ctx.runtime_lowerable || !is_compile_time_only_type(ty) {
            return;
        }

        self.diagnostics.push(Diagnostic::error(
            format!("{message}; got compile-time-only `{}`", ty.display()),
            Some(span),
        ));
    }
}

fn is_compile_time_only_type(ty: &Type) -> bool {
    matches!(ty, Type::Type | Type::Module(_))
}

fn proc_is_runtime_lowerable(head: &ProcHead) -> bool {
    !head.comptime
        && head
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && !is_compile_time_only_type(&head.return_type)
}

fn lookup_field_type(
    ty: &Type,
    field: &str,
    struct_table: &StructTable,
    diagnostics: &mut Vec<Diagnostic>,
) -> Type {
    match ty {
        Type::Struct(name) => struct_table
            .get(name)
            .and_then(|info| info.fields.get(field))
            .cloned()
            .unwrap_or_else(|| {
                diagnostics.push(Diagnostic::error(
                    format!("struct `{name}` has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }),
        Type::Slice(element) => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: element.clone(),
                mutable: false,
            },
            _ => {
                diagnostics.push(Diagnostic::error(
                    format!("slice has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::String => match field {
            "len" => Type::U64,
            "ptr" => Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
            },
            _ => {
                diagnostics.push(Diagnostic::error(
                    format!("string has no field `{field}`"),
                    None,
                ));
                Type::Unknown
            }
        },
        Type::Unknown => Type::Unknown,
        Type::Module(_) => {
            diagnostics.push(Diagnostic::error(
                format!("module containers have no value field `{field}`"),
                None,
            ));
            Type::Unknown
        }
        other => {
            diagnostics.push(Diagnostic::error(
                format!("type `{}` has no field `{field}`", other.display()),
                None,
            ));
            Type::Unknown
        }
    }
}

fn analyze_match_pattern(
    pattern: &syntax::MatchPatternSyntax,
    value_ty: &Type,
    diagnostics: &mut Vec<Diagnostic>,
) -> MatchPattern {
    match pattern {
        syntax::MatchPatternSyntax::Wildcard(span) => MatchPattern::Wildcard(*span),
        syntax::MatchPatternSyntax::Int(value, span) => {
            if !types_compatible_with_value(value_ty, &Type::ConstInt, Some(&Value::Int(*value))) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "match pattern `{value}` is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::Int(*value, *span)
        }
        syntax::MatchPatternSyntax::Bool(value, span) => {
            if *value_ty != Type::Bool && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "boolean match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::Bool(*value, *span)
        }
        syntax::MatchPatternSyntax::String(value, span) => {
            if *value_ty != Type::String && *value_ty != Type::Unknown {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "string match pattern is not compatible with `{}`",
                        value_ty.display()
                    ),
                    Some(*span),
                ));
            }
            MatchPattern::String(value.clone(), *span)
        }
    }
}

fn lower_binary_op(op: syntax::BinaryOpSyntax) -> BinaryOp {
    match op {
        syntax::BinaryOpSyntax::Add => BinaryOp::Add,
        syntax::BinaryOpSyntax::Sub => BinaryOp::Sub,
        syntax::BinaryOpSyntax::Mul => BinaryOp::Mul,
        syntax::BinaryOpSyntax::Div => BinaryOp::Div,
        syntax::BinaryOpSyntax::Rem => BinaryOp::Rem,
        syntax::BinaryOpSyntax::AddWrap => BinaryOp::AddWrap,
        syntax::BinaryOpSyntax::SubWrap => BinaryOp::SubWrap,
        syntax::BinaryOpSyntax::MulWrap => BinaryOp::MulWrap,
        syntax::BinaryOpSyntax::BitAnd => BinaryOp::BitAnd,
        syntax::BinaryOpSyntax::BitOr => BinaryOp::BitOr,
        syntax::BinaryOpSyntax::BitXor => BinaryOp::BitXor,
        syntax::BinaryOpSyntax::BitShl => BinaryOp::BitShl,
        syntax::BinaryOpSyntax::BitShr => BinaryOp::BitShr,
    }
}

fn analyze_binary_expr(
    lhs: &Expr,
    op: BinaryOp,
    rhs: &Expr,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>) {
    let Some(common_ty) = resolve_binary_type(lhs, rhs, op, diagnostics, span) else {
        return (Type::Unknown, None);
    };

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), Type::ConstInt) => {
            eval_const_int_binary(*left, op, *right, diagnostics, span).map(Value::Int)
        }
        _ => None,
    };

    (common_ty, const_value)
}

fn resolve_binary_type(
    lhs: &Expr,
    rhs: &Expr,
    op: BinaryOp,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<Type> {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        return Some(Type::ConstInt);
    }

    let result_ty = if lhs.ty == Type::ConstInt {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    };

    if matches!(result_ty, Type::Unknown | Type::ConstInt) {
        diagnostics.push(Diagnostic::error(
            "operator operands could not be typed",
            Some(span),
        ));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "operator operands `{}` and `{}` are not compatible",
                lhs.ty.display(),
                rhs.ty.display()
            ),
            Some(span),
        ));
        return None;
    }

    if is_wrapping_op(op) || is_bitwise_op(op) {
        if !is_integer_like(&result_ty) {
            diagnostics.push(Diagnostic::error(
                "wrapping and bitwise operators require integer operands",
                Some(span),
            ));
            return None;
        }
    } else if !is_numeric_like(&result_ty) {
        diagnostics.push(Diagnostic::error(
            "arithmetic operators require numeric operands",
            Some(span),
        ));
        return None;
    }

    Some(result_ty)
}

fn eval_const_int_binary(
    lhs: i64,
    op: BinaryOp,
    rhs: i64,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<i64> {
    match op {
        BinaryOp::Add => lhs.checked_add(rhs),
        BinaryOp::Sub => lhs.checked_sub(rhs),
        BinaryOp::Mul => lhs.checked_mul(rhs),
        BinaryOp::Div => {
            if rhs == 0 {
                diagnostics.push(Diagnostic::error(
                    "divide by zero in compile-time constant",
                    Some(span),
                ));
                None
            } else {
                lhs.checked_div(rhs)
            }
        }
        BinaryOp::Rem => {
            if rhs == 0 {
                diagnostics.push(Diagnostic::error(
                    "modulo by zero in compile-time constant",
                    Some(span),
                ));
                None
            } else {
                lhs.checked_rem(rhs)
            }
        }
        BinaryOp::AddWrap => Some(lhs.wrapping_add(rhs)),
        BinaryOp::SubWrap => Some(lhs.wrapping_sub(rhs)),
        BinaryOp::MulWrap => Some(lhs.wrapping_mul(rhs)),
        BinaryOp::BitAnd => Some(lhs & rhs),
        BinaryOp::BitOr => Some(lhs | rhs),
        BinaryOp::BitXor => Some(lhs ^ rhs),
        BinaryOp::BitShl => u32::try_from(rhs).ok().map(|rhs| lhs.wrapping_shl(rhs)),
        BinaryOp::BitShr => u32::try_from(rhs).ok().map(|rhs| lhs.wrapping_shr(rhs)),
    }
    .or_else(|| {
        diagnostics.push(Diagnostic::error(
            "compile-time integer operation overflowed or was invalid",
            Some(span),
        ));
        None
    })
}

fn is_wrapping_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::AddWrap | BinaryOp::SubWrap | BinaryOp::MulWrap
    )
}

fn is_bitwise_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::BitShl | BinaryOp::BitShr
    )
}

fn is_integer_like(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Isize
            | Type::Usize
            | Type::ConstInt
    )
}

fn is_numeric_like(ty: &Type) -> bool {
    is_integer_like(ty) || matches!(ty, Type::F32 | Type::F64)
}

fn types_compatible_with_value(
    expected: &Type,
    actual: &Type,
    const_value: Option<&Value>,
) -> bool {
    if expected == actual {
        return true;
    }

    match (expected, actual, const_value) {
        (target, Type::ConstInt, Some(Value::Int(value))) => can_coerce_const_int(*value, target),
        _ => false,
    }
}

fn can_coerce_const_int(value: i64, target: &Type) -> bool {
    match target {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 | Type::Isize => true,
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 | Type::Usize => u64::try_from(value).is_ok(),
        Type::F32 | Type::F64 => true,
        _ => false,
    }
}

fn resolve_for_range_type(
    start: &Expr,
    end: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Type {
    let ty = match (&start.ty, &end.ty) {
        (Type::Unknown, _) | (_, Type::Unknown) => Type::Unknown,
        (Type::ConstInt, Type::ConstInt) => Type::Isize,
        (Type::ConstInt, other) => other.clone(),
        (other, Type::ConstInt) => other.clone(),
        (lhs, rhs) if lhs == rhs => lhs.clone(),
        _ => {
            diagnostics.push(Diagnostic::error(
                format!(
                    "`for` range bounds `{}` and `{}` are not compatible",
                    start.ty.display(),
                    end.ty.display()
                ),
                Some(span),
            ));
            Type::Unknown
        }
    };

    if ty != Type::Unknown && !is_integer_like(&ty) {
        diagnostics.push(Diagnostic::error(
            format!(
                "`for` ranges require integer bounds, got `{}`",
                ty.display()
            ),
            Some(span),
        ));
        return Type::Unknown;
    }

    if ty != Type::Unknown
        && (!types_compatible_with_value(&ty, &start.ty, start.const_value.as_ref())
            || !types_compatible_with_value(&ty, &end.ty, end.const_value.as_ref()))
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "`for` range bounds `{}` and `{}` are not compatible with `{}`",
                start.ty.display(),
                end.ty.display(),
                ty.display()
            ),
            Some(span),
        ));
        return Type::Unknown;
    }

    ty
}

pub(crate) fn syntax_expr_span(expr: &syntax::ExprSyntax) -> Span {
    match expr {
        syntax::ExprSyntax::Int(_) | syntax::ExprSyntax::Bool(_) => Span::new(0, 0),
        syntax::ExprSyntax::String(_, span)
        | syntax::ExprSyntax::StructType(_, span)
        | syntax::ExprSyntax::StructValue(_, _, span)
        | syntax::ExprSyntax::AddressOf(_, span)
        | syntax::ExprSyntax::Deref(_, span)
        | syntax::ExprSyntax::Neg(_, span)
        | syntax::ExprSyntax::Binary(_, _, _, span) => *span,
        syntax::ExprSyntax::Name(name) => name.span,
        syntax::ExprSyntax::Builtin(name) => name.span,
        syntax::ExprSyntax::Field(_, field) => field.span,
        syntax::ExprSyntax::Call(callee, args) => args
            .last()
            .map(syntax_expr_span)
            .unwrap_or_else(|| syntax_expr_span(callee)),
    }
}

fn expr_place_is_mutable(expr: &Expr, env: &ScopeStack) -> bool {
    match &expr.kind {
        ExprKind::Name(name) => env
            .get(name)
            .map(|binding| binding.mutable)
            .unwrap_or(false),
        ExprKind::Deref(base) => match &base.ty {
            Type::Pointer { mutable, .. } => *mutable,
            _ => false,
        },
        ExprKind::Field(base, _) => expr_place_is_mutable(base, env),
        _ => false,
    }
}

fn expr_is_place(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) => true,
        ExprKind::Deref(base) => matches!(base.ty, Type::Pointer { .. } | Type::Unknown),
        ExprKind::Field(base, _) => expr_is_place(base),
        _ => false,
    }
}

impl ScopeStack {
    fn new() -> Self {
        Self {
            scopes: vec![HashMap::new()],
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        assert!(self.scopes.len() > 1, "cannot pop root scope");
        self.scopes.pop();
    }

    fn insert(&mut self, name: String, binding: BindingInfo) {
        self.scopes
            .last_mut()
            .expect("scope stack must have a current scope")
            .insert(name, binding);
    }

    fn get(&self, name: &str) -> Option<&BindingInfo> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }
}

pub(crate) fn lower_type(ty: &syntax::TypeSyntax) -> Type {
    match ty {
        syntax::TypeSyntax::Named { name, .. } if name == "type" => Type::Type,
        syntax::TypeSyntax::Named { name, .. } if name == "bool" => Type::Bool,
        syntax::TypeSyntax::Named { name, .. } if name == "i8" => Type::I8,
        syntax::TypeSyntax::Named { name, .. } if name == "i16" => Type::I16,
        syntax::TypeSyntax::Named { name, .. } if name == "i32" => Type::I32,
        syntax::TypeSyntax::Named { name, .. } if name == "i64" => Type::I64,
        syntax::TypeSyntax::Named { name, .. } if name == "u8" => Type::U8,
        syntax::TypeSyntax::Named { name, .. } if name == "u16" => Type::U16,
        syntax::TypeSyntax::Named { name, .. } if name == "u32" => Type::U32,
        syntax::TypeSyntax::Named { name, .. } if name == "u64" => Type::U64,
        syntax::TypeSyntax::Named { name, .. } if name == "isize" => Type::Isize,
        syntax::TypeSyntax::Named { name, .. } if name == "usize" => Type::Usize,
        syntax::TypeSyntax::Named { name, .. } if name == "f32" => Type::F32,
        syntax::TypeSyntax::Named { name, .. } if name == "f64" => Type::F64,
        syntax::TypeSyntax::Named { name, .. } if name == "string" => Type::String,
        syntax::TypeSyntax::Named { name, .. } => Type::Struct(name.clone()),
        syntax::TypeSyntax::Call { .. } => Type::Struct(format_type_syntax(ty)),
        syntax::TypeSyntax::Slice { element, .. } => Type::Slice(Arc::new(lower_type(element))),
        syntax::TypeSyntax::Pointer {
            pointee, mutable, ..
        } => Type::Pointer {
            pointee: Arc::new(lower_type(pointee)),
            mutable: *mutable,
        },
    }
}

pub fn format_type_syntax(ty: &syntax::TypeSyntax) -> String {
    match ty {
        syntax::TypeSyntax::Named { name, .. } => name.clone(),
        syntax::TypeSyntax::Call { callee, args, .. } => format!(
            "{}({})",
            callee,
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::TypeSyntax::Slice { element, .. } => format!("[]{}", format_type_syntax(element)),
        syntax::TypeSyntax::Pointer {
            pointee, mutable, ..
        } => {
            if *mutable {
                format!("^mut {}", format_type_syntax(pointee))
            } else {
                format!("^{}", format_type_syntax(pointee))
            }
        }
    }
}

fn resolve_type_reference(
    ty: &syntax::TypeSyntax,
    struct_table: &StructTable,
) -> Option<TypeReference> {
    match ty {
        syntax::TypeSyntax::Call { args, .. } => {
            for arg in args {
                if let Some(reference) = resolve_type_reference_in_expr(arg, struct_table) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::TypeSyntax::Named { name, span }
            if !matches!(
                name.as_str(),
                "type"
                    | "bool"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "isize"
                    | "usize"
                    | "f32"
                    | "f64"
                    | "string"
            ) =>
        {
            struct_table.get(name).map(|info| TypeReference {
                span: *span,
                name: name.clone(),
                definition_span: info.definition_span,
            })
        }
        syntax::TypeSyntax::Slice { element, .. }
        | syntax::TypeSyntax::Pointer {
            pointee: element, ..
        } => resolve_type_reference(element, struct_table),
        _ => None,
    }
}

fn resolve_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    struct_table: &StructTable,
) -> Option<TypeReference> {
    match expr {
        syntax::ExprSyntax::StructType(fields, _) => {
            for field in fields {
                if let Some(reference) = resolve_type_reference(&field.ty, struct_table) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::StructValue(ty, fields, _) => {
            if let Some(reference) = resolve_type_reference(ty, struct_table) {
                return Some(reference);
            }
            for field in fields {
                if let Some(reference) = resolve_type_reference_in_expr(&field.value, struct_table)
                {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::Call(callee, args) => {
            if let Some(reference) = resolve_type_reference_in_expr(callee, struct_table) {
                return Some(reference);
            }
            for arg in args {
                if let Some(reference) = resolve_type_reference_in_expr(arg, struct_table) {
                    return Some(reference);
                }
            }
            None
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Field(inner, _) => {
            resolve_type_reference_in_expr(inner, struct_table)
        }
        syntax::ExprSyntax::Neg(inner, _) => resolve_type_reference_in_expr(inner, struct_table),
        syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
            resolve_type_reference_in_expr(lhs, struct_table)
                .or_else(|| resolve_type_reference_in_expr(rhs, struct_table))
        }
        syntax::ExprSyntax::Name(name)
            if !matches!(
                name.name.as_str(),
                "type"
                    | "bool"
                    | "i8"
                    | "i16"
                    | "i32"
                    | "i64"
                    | "u8"
                    | "u16"
                    | "u32"
                    | "u64"
                    | "isize"
                    | "usize"
                    | "f32"
                    | "f64"
                    | "string"
            ) =>
        {
            struct_table.get(&name.name).map(|info| TypeReference {
                span: name.span,
                name: name.name.clone(),
                definition_span: info.definition_span,
            })
        }
        syntax::ExprSyntax::Int(_)
        | syntax::ExprSyntax::Bool(_)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::Name(_)
        | syntax::ExprSyntax::Builtin(_) => None,
    }
}

fn collect_block_type_references(
    block: &syntax::BlockSyntax,
    struct_table: &StructTable,
    refs: &mut Vec<TypeReference>,
) {
    for statement in &block.statements {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                if let Some(ty) = &binding.ty
                    && let Some(reference) = resolve_type_reference(ty, struct_table)
                {
                    refs.push(reference);
                }
            }
            syntax::StmtSyntax::Match(match_stmt) => {
                if let Some(reference) =
                    resolve_type_reference_in_expr(&match_stmt.value, struct_table)
                {
                    refs.push(reference);
                }
                for arm in &match_stmt.arms {
                    collect_block_type_references(&arm.block, struct_table, refs);
                }
            }
            syntax::StmtSyntax::For(for_stmt) => {
                match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => {
                        if let Some(reference) = resolve_type_reference_in_expr(expr, struct_table)
                        {
                            refs.push(reference);
                        }
                    }
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        if let Some(reference) = resolve_type_reference_in_expr(start, struct_table)
                        {
                            refs.push(reference);
                        }
                        if let Some(reference) = resolve_type_reference_in_expr(end, struct_table) {
                            refs.push(reference);
                        }
                    }
                }
                collect_block_type_references(&for_stmt.body, struct_table, refs);
            }
            _ => {}
        }
    }
}

fn resolve_container_member(
    base: &Expr,
    member_name: &str,
    member_span: Span,
    decl_table: &DeclTable,
    heads: &[&DeclHead],
    module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Arc<ResolvedName>>) {
    if let Type::Module(path) = &base.ty {
        return resolve_module_member(path, member_name, member_span, module_registry, diagnostics);
    }

    let Some(base_resolved) = &base.resolved_to else {
        return (Type::Unknown, None);
    };
    let Some(base_decl) = decl_table.get(&base_resolved.name) else {
        diagnostics.push(Diagnostic::error(
            format!("`{}` is not a container", base_resolved.name),
            Some(member_span),
        ));
        return (Type::Unknown, None);
    };
    let parent_container_id = base_decl.container_id;
    let resolved = heads.iter().find_map(|head| match *head {
        DeclHead::Struct(item)
            if item.parent_container_id == parent_container_id && item.name == member_name =>
        {
            Some((Type::Struct(item.name.clone()), item.definition_span))
        }
        DeclHead::Proc(item)
            if item.container_id == parent_container_id && item.name == member_name =>
        {
            Some((Type::Unknown, item.definition_span))
        }
        _ => None,
    });

    resolved
        .map(|(ty, definition_span)| {
            (
                ty,
                Some(Arc::new(ResolvedName {
                    name: member_name.to_string(),
                    definition_module: base_resolved
                        .canonical_path
                        .as_ref()
                        .map(|path| path.module.clone())
                        .unwrap_or_else(|| base_resolved.definition_module.clone()),
                    definition_span,
                    kind: ResolvedKind::ContainerMember,
                    canonical_path: base_resolved
                        .canonical_path
                        .as_ref()
                        .map(|path| path.child(member_name)),
                })),
            )
        })
        .unwrap_or_else(|| {
            diagnostics.push(Diagnostic::error(
                format!(
                    "container `{}` has no member `{member_name}`",
                    base_resolved.name
                ),
                Some(member_span),
            ));
            (Type::Unknown, None)
        })
}

fn resolve_module_member(
    path: &CanonicalPath,
    member_name: &str,
    member_span: Span,
    module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Arc<ResolvedName>>) {
    if let Some(module) = module_registry.get(path)
        && let Some(member) = module.members.get(member_name)
    {
        return (
            member.ty.clone(),
            Some(Arc::new(ResolvedName {
                name: member_name.to_string(),
                definition_module: member.canonical_path.module.clone(),
                definition_span: member.definition_span,
                kind: ResolvedKind::ContainerMember,
                canonical_path: Some(member.canonical_path.clone()),
            })),
        );
    }

    diagnostics.push(Diagnostic::error(
        format!("module `{}` has no member `{member_name}`", path.mangle()),
        Some(member_span),
    ));
    (Type::Unknown, None)
}

fn evaluate_builtin_call(
    callee: &Expr,
    args: &[Expr],
    current_module: &ModuleKey,
    _module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match &callee.kind {
        ExprKind::Builtin(name) if name == "import" => {
            let Some(arg) = args.first() else {
                diagnostics.push(Diagnostic::error(
                    "@import expects one string argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            };
            let ExprKind::String(target) = &arg.kind else {
                diagnostics.push(Diagnostic::error(
                    "@import expects a string literal",
                    Some(arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            let Some(module_key) =
                resolve_import_target(current_module, target, arg.span, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let canonical_path = CanonicalPath::new(module_key);
            (
                Type::Module(canonical_path.clone()),
                None,
                Some(Arc::new(ResolvedName {
                    name: target.clone(),
                    definition_module: canonical_path.module.clone(),
                    definition_span: arg.span,
                    kind: ResolvedKind::ContainerMember,
                    canonical_path: Some(canonical_path),
                })),
            )
        }
        _ => (Type::Unknown, None, None),
    }
}

fn resolve_direct_call(
    callee: &Expr,
    args: &[Expr],
    heads: &[&DeclHead],
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(Type, Option<Arc<ResolvedName>>)> {
    let proc = find_called_proc_head(callee, heads)?;
    if proc.params.len() != args.len() {
        diagnostics.push(Diagnostic::error(
            format!(
                "proc `{}` expects {} arguments but got {}",
                proc.name,
                proc.params.len(),
                args.len()
            ),
            Some(callee.span),
        ));
        return Some((proc.return_type.clone(), callee.resolved_to.clone()));
    }

    for (arg, param) in args.iter().zip(&proc.params) {
        if arg.ty != Type::Unknown
            && !types_compatible_with_value(&param.binding.ty, &arg.ty, arg.const_value.as_ref())
        {
            diagnostics.push(Diagnostic::error(
                format!(
                    "argument for `{}` expects `{}` but got `{}`",
                    param.binding.name,
                    param.binding.ty.display(),
                    arg.ty.display()
                ),
                Some(arg.span),
            ));
        }
    }

    Some((proc.return_type.clone(), callee.resolved_to.clone()))
}

fn find_called_proc_head<'a>(callee: &Expr, heads: &'a [&'a DeclHead]) -> Option<&'a ProcHead> {
    if let Some(path) = callee
        .resolved_to
        .as_ref()
        .and_then(|resolved| resolved.canonical_path.as_ref())
    {
        return heads.iter().find_map(|head| match *head {
            DeclHead::Proc(proc) if proc.canonical_path == *path => Some(proc),
            _ => None,
        });
    }

    match &callee.kind {
        ExprKind::Name(name) => heads.iter().find_map(|head| match *head {
            DeclHead::Proc(proc) if proc.name == *name => Some(proc),
            _ => None,
        }),
        _ => None,
    }
}
