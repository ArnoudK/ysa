use super::analysis::{
    analyze_const_decl, analyze_proc_body, analyze_proc_body_with_context,
    empty_proc_decl_from_head,
};
use super::declaration_checks::{
    validate_flags_declarations, validate_opaque_proc_signatures, validate_protocol_constraints,
    validate_tag_reprs,
};
use super::headers::{resolve_proc_head_types, resolve_proc_head_types_with_module};
use super::type_lowering::{resolve_type_in_scope, resolve_type_in_scope_with_module};
use super::{
    Arc, ConstDecl, ConstHead, Decl, DeclHead, DeclId, DeclInfo, DeclTable, Diagnostic,
    ElaboratedModule, Expr, ExprId, ExprKind, GeneratedSyntaxMaps, HashMap, ModuleId,
    ModuleRegistry, ParamMode, ProcBodyAnalysisContext, ProcBodyResult, ProcDecl, ProcHead,
    SemanticModule, SourceSyntaxMaps, StructTable, Type, TypedModule, collect_decl_table,
    collect_source_syntax_maps, collect_struct_table_from_heads_with_imports,
    elaborated_containers, elaborated_heads, generated_syntax_maps, normalize_proc_body_types,
    normalize_proc_body_types_with_context, provenance_analysis_context, syntax,
    validate_struct_layouts_from_heads_with_imports,
};

/// Public typecheck elaborated module semantic operation.
#[must_use]
pub fn typecheck_elaborated_module(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    typecheck_elaborated_module_impl(syntax_module, elaborated, module_registry, true)
}

/// Public typecheck elaborated module headers semantic operation.
#[must_use]
pub fn typecheck_elaborated_module_headers(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    typecheck_elaborated_module_impl(syntax_module, elaborated, module_registry, false)
}

struct ModuleTypecheckContext<'a, 'syntax, 'generated> {
    elaborated: &'generated ElaboratedModule,
    module_registry: &'a ModuleRegistry,
    source_syntaxes: &'a SourceSyntaxMaps<'syntax>,
    generated_syntaxes: &'a GeneratedSyntaxMaps<'generated>,
    analyze_proc_bodies: bool,
}

fn analyze_module_consts(
    heads: &[DeclHead],
    struct_table: &StructTable,
    decl_table: &mut DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> (HashMap<DeclId, ConstDecl>, Vec<Diagnostic>) {
    let mut typed_consts = HashMap::new();
    let mut diagnostics = Vec::new();
    let generated = heads.iter().filter_map(|head| match head {
        DeclHead::Const(const_head)
            if context
                .generated_syntaxes
                .consts
                .get(const_head.decl_id)
                .is_some() =>
        {
            Some(const_head)
        }
        _ => None,
    });
    let source = heads.iter().filter_map(|head| match head {
        DeclHead::Const(const_head)
            if context
                .generated_syntaxes
                .consts
                .get(const_head.decl_id)
                .is_none() =>
        {
            Some(const_head)
        }
        _ => None,
    });
    for const_head in generated.chain(source) {
        let generated = context.generated_syntaxes.consts.get(const_head.decl_id);
        let evaluated = context
            .elaborated
            .evaluated_consts
            .iter()
            .find(|evaluated| evaluated.decl_id == const_head.decl_id);
        // A constant evaluated at compile time is analyzed with its value as
        // the initializer; a failed evaluation has already been reported.
        let source_syntax = match evaluated {
            Some(evaluated) => evaluated.syntax.as_ref(),
            None => context
                .source_syntaxes
                .consts
                .get(const_head.decl_id)
                .copied(),
        };
        let Some(const_syntax) = source_syntax.or_else(|| generated.map(|entry| entry.syntax))
        else {
            typed_consts.insert(const_head.decl_id, unknown_const_decl(const_head));
            continue;
        };
        let local = ProcBodyAnalysisContext::new(
            decl_table,
            &context.elaborated.module_key,
            context.elaborated.module_id,
            const_head.container_id,
        );
        let analysis = match generated {
            Some(generated) => {
                let Some(origin) = provenance_analysis_context(
                    generated.provenance,
                    const_head.container_id,
                    &context.elaborated.module_key,
                    context.elaborated.module_id,
                    decl_table,
                    context.module_registry,
                ) else {
                    diagnostics.push(Diagnostic::compile_error(
                        format!(
                            "compiler lost the module that generated `{}`",
                            const_head.name
                        ),
                        Some(const_head.source_name.span),
                    ));
                    typed_consts.insert(const_head.decl_id, unknown_const_decl(const_head));
                    continue;
                };
                origin
            }
            None => local,
        };
        let result = analyze_const_decl(
            const_syntax,
            const_head,
            struct_table,
            heads,
            analysis,
            context.module_registry,
        );
        // A generated constant's spans point into the module that generated it.
        let origin_path =
            (analysis.module_id != context.elaborated.module_id).then(|| analysis.module.display());
        diagnostics.extend(
            result
                .diagnostics
                .into_iter()
                .map(|diagnostic| match &origin_path {
                    Some(path) => diagnostic.with_source_path(*path),
                    None => diagnostic,
                }),
        );
        insert_typed_const(decl_table, &result.decl, context.elaborated.module_id);
        typed_consts.insert(result.decl.decl_id, result.decl);
    }
    (typed_consts, diagnostics)
}

fn unknown_const_decl(head: &ConstHead) -> ConstDecl {
    ConstDecl {
        decl_id: head.decl_id,
        container_id: head.container_id,
        canonical_path: head.canonical_path.clone(),
        source_name: head.source_name,
        name: head.name.clone(),
        visibility: head.visibility,
        note: head.note.clone(),
        ty: Type::Unknown,
        value: Expr {
            expr_id: ExprId(0),
            span: head.source_name.span,
            kind: ExprKind::Int(0),
            ty: Type::Unknown,
            const_value: None,
            resolved_to: None,
        },
    }
}

fn insert_typed_const(decl_table: &mut DeclTable, decl: &ConstDecl, module_id: ModuleId) {
    decl_table.insert(DeclInfo {
        decl_id: decl.decl_id,
        module_id,
        name: decl.name.clone(),
        visibility: decl.visibility,
        owner_container_id: decl.container_id,
        container_id: decl.container_id,
        definition_span: decl.source_name.span,
        canonical_path: decl.canonical_path.clone(),
        ty: decl.ty.clone(),
        const_value: decl.value.const_value.clone(),
    });
}

fn resolve_module_heads(
    heads: &[DeclHead],
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> Vec<DeclHead> {
    heads
        .iter()
        .map(|head| match head {
            DeclHead::Struct(item) => DeclHead::Struct(Arc::new(resolve_struct_head(
                item, heads, decl_table, context,
            ))),
            DeclHead::Protocol(protocol) => {
                let mut protocol = Arc::clone(protocol);
                for method in &mut Arc::make_mut(&mut protocol).methods {
                    *method = resolve_proc_head_types(
                        method,
                        method.container_id,
                        heads,
                        decl_table,
                        context.module_registry,
                    );
                }
                DeclHead::Protocol(protocol)
            }
            DeclHead::Proc(proc) => DeclHead::Proc(Arc::new(resolve_module_proc_head(
                proc, heads, decl_table, context,
            ))),
            DeclHead::Const(_) => head.clone(),
        })
        .collect()
}

fn resolve_struct_head(
    item: &crate::StructDecl,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> crate::StructDecl {
    let mut item = item.clone();
    let generated_context = context
        .generated_syntaxes
        .structs
        .get(item.decl_id)
        .and_then(|provenance| {
            provenance_analysis_context(
                provenance,
                item.container_id,
                &context.elaborated.module_key,
                context.elaborated.module_id,
                decl_table,
                context.module_registry,
            )
        });
    for field in &mut item.fields {
        if let Some(origin) = generated_context.as_ref() {
            resolve_type_in_scope_with_module(
                &mut field.ty,
                origin.lexical_container,
                heads,
                origin.decl_table,
                origin.module,
                context.module_registry,
            );
        } else {
            resolve_type_in_scope(
                &mut field.ty,
                item.container_id,
                heads,
                decl_table,
                context.module_registry,
            );
        }
    }
    item
}

fn resolve_module_proc_head(
    proc: &ProcHead,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> ProcHead {
    let origin = context
        .generated_syntaxes
        .procs
        .get(proc.decl_id)
        .and_then(|generated| {
            provenance_analysis_context(
                generated.provenance,
                proc.container_id,
                &context.elaborated.module_key,
                context.elaborated.module_id,
                decl_table,
                context.module_registry,
            )
        });
    origin.map_or_else(
        || {
            resolve_proc_head_types(
                proc,
                proc.container_id,
                heads,
                decl_table,
                context.module_registry,
            )
        },
        |origin| {
            resolve_proc_head_types_with_module(
                proc,
                origin.lexical_container,
                heads,
                origin.decl_table,
                origin.module,
                context.module_registry,
            )
        },
    )
}

fn collect_module_decls(
    heads: &[DeclHead],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    typed_consts: &mut HashMap<DeclId, ConstDecl>,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> (Vec<Decl>, Vec<Diagnostic>) {
    let mut decls = Vec::with_capacity(heads.len());
    let mut diagnostics = Vec::new();
    for head in heads {
        match head {
            DeclHead::Struct(item) => decls.push(Decl::Struct(Arc::clone(item))),
            DeclHead::Protocol(item) => decls.push(Decl::Protocol(Arc::clone(item))),
            DeclHead::Const(head) => {
                if let Some(decl) = typed_consts.remove(&head.decl_id) {
                    decls.push(Decl::Const(Arc::new(decl)));
                }
            }
            DeclHead::Proc(head) => {
                let result = typecheck_module_proc(head, heads, struct_table, decl_table, context);
                diagnostics.extend(result.diagnostics);
                decls.push(Decl::Proc(result.proc));
            }
        }
    }
    (decls, diagnostics)
}

fn typecheck_module_proc(
    head: &ProcHead,
    heads: &[DeclHead],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> ProcBodyResult {
    if !context.analyze_proc_bodies {
        return normalized_empty_proc(head, heads, decl_table, context.module_registry);
    }
    let generated = context.generated_syntaxes.procs.get(head.decl_id);
    let proc_syntax = context
        .source_syntaxes
        .procs
        .get(head.decl_id)
        .copied()
        .or_else(|| generated.map(|entry| entry.syntax));
    let Some(proc_syntax) = proc_syntax else {
        return normalized_empty_proc(head, heads, decl_table, context.module_registry);
    };
    if !head.comptime
        && head
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        return ProcBodyResult {
            proc: Arc::new(empty_proc_decl_from_head(head)),
            expr_facts: Vec::new(),
            specialization_uses: Vec::new(),
            diagnostics: Vec::new(),
        };
    }
    let origin = generated.and_then(|generated| {
        provenance_analysis_context(
            generated.provenance,
            head.container_id,
            &context.elaborated.module_key,
            context.elaborated.module_id,
            decl_table,
            context.module_registry,
        )
    });
    let mut result = origin.map_or_else(
        || {
            analyze_proc_body(
                proc_syntax,
                head,
                struct_table,
                decl_table,
                heads,
                context.elaborated.module_id,
                context.module_registry,
            )
        },
        |origin| {
            analyze_proc_body_with_context(
                proc_syntax,
                head,
                struct_table,
                heads,
                origin,
                context.module_registry,
            )
        },
    );
    normalize_analyzed_proc(
        Arc::make_mut(&mut result.proc),
        origin,
        heads,
        decl_table,
        context.module_registry,
    );
    result
}

fn normalized_empty_proc(
    head: &ProcHead,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let mut proc = empty_proc_decl_from_head(head);
    normalize_proc_body_types(&mut proc, heads, decl_table, module_registry);
    ProcBodyResult {
        proc: Arc::new(proc),
        expr_facts: Vec::new(),
        specialization_uses: Vec::new(),
        diagnostics: Vec::new(),
    }
}

fn normalize_analyzed_proc(
    proc: &mut ProcDecl,
    origin: Option<ProcBodyAnalysisContext<'_>>,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    if let Some(origin) = origin {
        normalize_proc_body_types_with_context(
            proc,
            origin.lexical_container,
            heads,
            origin.decl_table,
            origin.module,
            module_registry,
        );
    } else {
        normalize_proc_body_types(proc, heads, decl_table, module_registry);
    }
}

fn typecheck_elaborated_module_impl(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
    analyze_proc_bodies: bool,
) -> TypedModule {
    let heads = elaborated_heads(elaborated);
    let mut decl_table = collect_decl_table(&heads, elaborated.module_id);
    let mut diagnostics = Vec::new();
    let mut imported_structs = StructTable::default();
    imported_structs.extend_from_module_registry(module_registry);
    let mut struct_table = collect_struct_table_from_heads_with_imports(&heads, &imported_structs);
    struct_table.extend_from(&imported_structs);
    let mut decls = Vec::with_capacity(heads.len());
    let mut source_syntaxes = collect_source_syntax_maps(syntax_module, &decl_table);
    diagnostics.append(&mut source_syntaxes.diagnostics);
    let generated_syntaxes = generated_syntax_maps(elaborated);
    let context = ModuleTypecheckContext {
        elaborated,
        module_registry,
        source_syntaxes: &source_syntaxes,
        generated_syntaxes: &generated_syntaxes,
        analyze_proc_bodies,
    };
    let (mut typed_consts, const_diagnostics) =
        analyze_module_consts(&heads, &struct_table, &mut decl_table, &context);
    diagnostics.extend(const_diagnostics);

    let resolved_heads = resolve_module_heads(&heads, &decl_table, &context);
    diagnostics.extend(validate_flags_declarations(&resolved_heads));
    diagnostics.extend(validate_tag_reprs(&resolved_heads));
    diagnostics.extend(validate_protocol_constraints(&resolved_heads));
    let (exports, export_diagnostics) = crate::collect_export_decls(syntax_module, &resolved_heads);
    diagnostics.extend(export_diagnostics);
    let (global_asm, global_asm_diagnostics) = crate::collect_global_asm(syntax_module);
    diagnostics.extend(global_asm_diagnostics);
    decl_table = collect_decl_table(&resolved_heads, elaborated.module_id);
    for typed_const in typed_consts.values() {
        decl_table.insert(DeclInfo {
            decl_id: typed_const.decl_id,
            module_id: elaborated.module_id,
            name: typed_const.name.clone(),
            visibility: typed_const.visibility,
            owner_container_id: typed_const.container_id,
            container_id: typed_const.container_id,
            definition_span: typed_const.source_name.span,
            canonical_path: typed_const.canonical_path.clone(),
            ty: typed_const.ty.clone(),
            const_value: typed_const.value.const_value.clone(),
        });
    }
    struct_table = collect_struct_table_from_heads_with_imports(&resolved_heads, &imported_structs);
    struct_table.extend_from(&imported_structs);
    diagnostics.extend(validate_struct_layouts_from_heads_with_imports(
        &resolved_heads,
        &imported_structs,
    ));
    diagnostics.extend(validate_opaque_proc_signatures(
        &resolved_heads,
        &struct_table,
    ));

    let (typed_decls, body_diagnostics) = collect_module_decls(
        &resolved_heads,
        &struct_table,
        &decl_table,
        &mut typed_consts,
        &context,
    );
    decls.extend(typed_decls);
    diagnostics.extend(body_diagnostics);

    TypedModule {
        module: SemanticModule {
            module_id: elaborated.module_id,
            module_key: elaborated.module_key.clone(),
            canonical_path: elaborated.canonical_path.clone(),
            root_container: elaborated.root_container,
            package: elaborated.package.clone(),
            containers: elaborated_containers(elaborated),
            decls,
            exports,
            global_asm,
        },
        diagnostics,
    }
}
