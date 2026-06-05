use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use ysa_diagnostics::Diagnostic;
use ysa_sema::{
    CanonicalPath, ComptimeModuleInput, Decl, GeneratedDeclSyntax, RegistrationRequest,
    SemanticModule, Stmt, TypedModule, Value, collect_registration_requests_for_proc_with_modules,
    elaborate_declared_module_with_requests, resolve_proc_head_syntax_types,
    specialization_registration_request, substitute_type_args,
};

use super::{
    Db, SourceProgram, canonical_path_without_instantiation, declared_module_query,
    dedup_diagnostics, elaborated_heads, elaborated_module_query, empty_proc_body_for_head,
    generated_proc_body, imported_source_programs_recursive, proc_body_query, proc_syntax_for_head,
    typed_module_query,
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReachableTypedModule {
    pub(crate) source: SourceProgram,
    pub(crate) typed: Arc<TypedModule>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProgramGraph {
    pub(crate) modules: Vec<ReachableTypedModule>,
    pub(crate) reified_specializations: Vec<ReifiedSpecialization>,
    pub(crate) reified_generated_decls: Vec<ReifiedGeneratedDecl>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReifiedSpecialization {
    pub(crate) source: CanonicalPath,
    pub(crate) instantiated: CanonicalPath,
    pub(crate) owner: SourceProgram,
    pub(crate) decl_id: ysa_sema::DeclId,
    pub(crate) call_span: ysa_diagnostics::Span,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReifiedGeneratedDecl {
    pub(crate) owner: SourceProgram,
    pub(crate) decl: Decl,
}

#[derive(Clone)]
pub(crate) struct ProcLocation {
    pub(crate) source: SourceProgram,
    pub(crate) decl_index: usize,
    pub(crate) head: Arc<ysa_sema::ProcHead>,
    pub(crate) analysis_head: Option<Arc<ysa_sema::ProcHead>>,
    pub(crate) generated_syntax: Option<Arc<ysa_syntax::ProcSyntax>>,
    pub(crate) origin_source: Option<SourceProgram>,
}

impl ProcLocation {
    pub(crate) fn analysis_head(&self) -> &ysa_sema::ProcHead {
        self.analysis_head
            .as_deref()
            .unwrap_or_else(|| self.head.as_ref())
    }
}

#[salsa::tracked]
pub(crate) fn program_graph_query(db: &dyn Db, root: SourceProgram) -> Arc<ProgramGraph> {
    let graph = build_program_graph(db, root);
    Arc::new(graph)
}

#[salsa::tracked]
pub(crate) fn reachable_typed_modules_query(
    db: &dyn Db,
    root: SourceProgram,
) -> Arc<Vec<ReachableTypedModule>> {
    Arc::new(program_graph_query(db, root).modules.clone())
}

fn build_program_graph(db: &dyn Db, root: SourceProgram) -> ProgramGraph {
    let sources = std::iter::once(root)
        .chain(imported_source_programs_recursive(db, root))
        .collect::<Vec<_>>();
    let headers = sources
        .iter()
        .map(|source| (*source, typed_module_query(db, *source)))
        .collect::<Vec<_>>();
    let elaborated_modules = sources
        .iter()
        .map(|source| (*source, elaborated_module_query(db, *source)))
        .collect::<HashMap<_, _>>();
    let source_by_module_key = headers
        .iter()
        .map(|(source, typed)| (typed.module.module_key.clone(), *source))
        .collect::<HashMap<_, _>>();
    let mut proc_locations = headers
        .iter()
        .flat_map(|(source, typed)| {
            let declared = declared_module_query(db, *source);
            let declared_proc_heads = declared
                .source_heads
                .iter()
                .enumerate()
                .filter_map(|(index, head)| match head {
                    ysa_sema::DeclHead::Proc(proc) => Some((proc.canonical_path.clone(), index)),
                    _ => None,
                })
                .collect::<HashMap<_, _>>();
            let elaborated = elaborated_modules.get(source);
            let source_by_module_key = source_by_module_key.clone();
            typed
                .module
                .decls
                .iter()
                .enumerate()
                .filter_map(move |(decl_index, decl)| match decl {
                    Decl::Proc(proc) if !proc.comptime => {
                        let head = declared_proc_heads
                            .get(&proc.canonical_path)
                            .and_then(|index| match &declared.source_heads[*index] {
                                ysa_sema::DeclHead::Proc(head) => Some(head.clone()),
                                ysa_sema::DeclHead::Struct(_)
                                | ysa_sema::DeclHead::Protocol(_)
                                | ysa_sema::DeclHead::Const(_) => None,
                            })
                            .unwrap_or_else(|| ysa_sema::ProcHead {
                                decl_id: proc.decl_id,
                                container_id: proc.container_id,
                                canonical_path: proc.canonical_path.clone(),
                                name: proc.name.clone(),
                                definition_span: proc.definition_span,
                                note: proc.note.clone(),
                                comptime: proc.comptime,
                                params: proc.params.clone(),
                                return_type: proc.return_type.clone(),
                            });
                        let generated = elaborated.and_then(|elaborated| {
                            elaborated
                                .module
                                .generated_decls
                                .iter()
                                .find(|decl| decl.canonical_path == proc.canonical_path)
                        });
                        let generated_syntax = generated.and_then(|decl| match &decl.syntax {
                            Some(GeneratedDeclSyntax::Proc(syntax)) => {
                                Some(Arc::new(syntax.clone()))
                            }
                            Some(GeneratedDeclSyntax::Const(_)) | None => None,
                        });
                        let origin_source = generated.and_then(|decl| {
                            source_by_module_key
                                .get(&decl.provenance.origin_module_key)
                                .copied()
                        });
                        Some((
                            proc.canonical_path.clone(),
                            ProcLocation {
                                source: *source,
                                decl_index,
                                head: Arc::new(head),
                                analysis_head: None,
                                generated_syntax,
                                origin_source,
                            },
                        ))
                    }
                    Decl::Proc(_) | Decl::Const(_) | Decl::Protocol(_) | Decl::Struct(_) => None,
                })
        })
        .collect::<HashMap<_, _>>();
    let mut next_specialization_decl_ids = headers
        .iter()
        .map(|(source, typed)| {
            let max_decl_id = typed
                .module
                .decls
                .iter()
                .map(|decl| match decl {
                    Decl::Struct(item) => item.decl_id.0,
                    Decl::Protocol(item) => item.decl_id.0,
                    Decl::Const(item) => item.decl_id.0,
                    Decl::Proc(item) => item.decl_id.0,
                })
                .max()
                .map(|id| id + 1)
                .unwrap_or(0);
            (*source, max_decl_id)
        })
        .collect::<HashMap<_, _>>();

    let mut queue = VecDeque::new();
    for (source, typed) in &headers {
        for decl in &typed.module.decls {
            let Decl::Proc(proc) = decl else {
                continue;
            };
            if *source == root && proc.name == "main" && !proc.comptime {
                queue.push_back(proc.canonical_path.clone());
            }
        }
    }

    let mut reachable = HashSet::new();
    let mut bodies = HashMap::new();
    let mut body_diagnostics = HashMap::<SourceProgram, Vec<Diagnostic>>::new();
    let mut reified_specializations = Vec::new();
    let mut reified_generated_decls = Vec::new();
    while let Some(path) = queue.pop_front() {
        if !reachable.insert(path.clone()) {
            continue;
        }
        let lookup_path = if proc_locations.contains_key(&path) {
            path.clone()
        } else {
            canonical_path_without_instantiation(&path)
        };
        let Some(location) = proc_locations.get(&lookup_path).cloned() else {
            continue;
        };
        let body = if let Some(syntax) = location.generated_syntax.as_ref() {
            generated_proc_body(
                db,
                &location,
                syntax.as_ref(),
                path.clone(),
                location.origin_source.unwrap_or(location.source),
                &reified_generated_decls,
            )
        } else if path.instantiation.is_some() {
            let mut head = location.head.as_ref().clone();
            head.canonical_path = path.clone();
            Arc::new(empty_proc_body_for_head(
                &head,
                Diagnostic::error(
                    format!(
                        "internal error: specialization `{}` was not reified before body analysis",
                        path.mangle()
                    ),
                    Some(location.head.definition_span),
                ),
            ))
        } else {
            proc_body_query(db, location.source, location.decl_index as u32)
        };
        let specialization_diagnostics = collect_specialization_uses(
            db,
            &body.specialization_uses,
            &mut proc_locations,
            &mut queue,
            &mut next_specialization_decl_ids,
            &mut reified_specializations,
            &mut reified_generated_decls,
        );
        body_diagnostics
            .entry(location.source)
            .or_default()
            .extend(specialization_diagnostics);
        collect_called_proc_paths(&body.proc.body, &proc_locations, &mut queue);
        body_diagnostics
            .entry(location.source)
            .or_default()
            .extend_from_slice(&body.diagnostics);
        bodies.insert(path, body);
    }

    ProgramGraph {
        modules: headers
            .into_iter()
            .map(|(source, typed)| {
                let mut diagnostics = typed.diagnostics.clone();
                diagnostics.extend(body_diagnostics.remove(&source).unwrap_or_default());
                ReachableTypedModule {
                    source,
                    typed: Arc::new(TypedModule {
                        diagnostics: dedup_diagnostics(diagnostics),
                        module: module_with_reachable_proc_bodies(
                            &typed.module,
                            &mut bodies,
                            reified_generated_decls
                                .iter()
                                .filter(|decl| decl.owner == source)
                                .map(|decl| &decl.decl),
                        ),
                    }),
                }
            })
            .collect(),
        reified_specializations,
        reified_generated_decls,
    }
}

fn module_with_reachable_proc_bodies<'a>(
    module: &SemanticModule,
    bodies: &mut HashMap<CanonicalPath, Arc<ysa_sema::ProcBodyResult>>,
    generated_decls: impl IntoIterator<Item = &'a Decl>,
) -> SemanticModule {
    let mut decls = Vec::with_capacity(module.decls.len());
    for decl in &module.decls {
        match decl {
            Decl::Proc(proc) => {
                if let Some(body) = bodies.remove(&proc.canonical_path) {
                    decls.push(Decl::Proc(proc_decl_from_body(body)));
                }
            }
            Decl::Protocol(_) | Decl::Const(_) | Decl::Struct(_) => decls.push(decl.clone()),
        }
    }
    let instantiated_proc_paths = bodies
        .keys()
        .filter(|path| {
            path.instantiation.is_some()
                && path.module == module.module_key
                && !decls
                    .iter()
                    .any(|existing| decl_canonical_path(existing) == *path)
        })
        .cloned()
        .collect::<Vec<_>>();
    for path in instantiated_proc_paths {
        if let Some(body) = bodies.remove(&path) {
            decls.push(Decl::Proc(proc_decl_from_body(body)));
        }
    }
    for decl in generated_decls {
        let path = decl_canonical_path(decl);
        if path.module == module.module_key
            && !decls
                .iter()
                .any(|existing| decl_canonical_path(existing) == path)
        {
            decls.push(decl.clone());
        }
    }
    SemanticModule {
        module_id: module.module_id,
        module_key: module.module_key.clone(),
        canonical_path: module.canonical_path.clone(),
        root_container: module.root_container,
        package: module.package.clone(),
        containers: module.containers.clone(),
        decls,
    }
}

fn proc_decl_from_body(body: Arc<ysa_sema::ProcBodyResult>) -> ysa_sema::ProcDecl {
    match Arc::try_unwrap(body) {
        Ok(body) => body.proc,
        Err(body) => body.proc.clone(),
    }
}

fn decl_canonical_path(decl: &Decl) -> &CanonicalPath {
    match decl {
        Decl::Struct(item) => &item.canonical_path,
        Decl::Protocol(item) => &item.canonical_path,
        Decl::Const(item) => &item.canonical_path,
        Decl::Proc(item) => &item.canonical_path,
    }
}

fn collect_specialization_uses(
    db: &dyn Db,
    uses: &[ysa_sema::SpecializationUse],
    proc_locations: &mut HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
    next_decl_ids: &mut HashMap<SourceProgram, u32>,
    reified_specializations: &mut Vec<ReifiedSpecialization>,
    reified_generated_decls: &mut Vec<ReifiedGeneratedDecl>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for specialization_use in uses {
        if proc_locations.contains_key(&specialization_use.instantiated) {
            queue.push_back(specialization_use.instantiated.clone());
            continue;
        }
        let Some(source_location) = proc_locations.get(&specialization_use.source).cloned() else {
            diagnostics.push(Diagnostic::error(
                format!(
                    "internal error: missing source generic proc `{}` for specialization `{}`",
                    specialization_use.source.mangle(),
                    specialization_use.instantiated.mangle()
                ),
                Some(specialization_use.call_span),
            ));
            continue;
        };
        let parsed = super::parse_query(db, source_location.source);
        let elaborated = elaborated_module_query(db, source_location.source);
        let heads = elaborated_heads(&elaborated.module);
        let Some(source_syntax) = proc_syntax_for_head(
            &parsed.module,
            &elaborated.module,
            &heads,
            source_location.decl_index as u32,
            &source_location.head,
        ) else {
            diagnostics.push(Diagnostic::error(
                format!(
                    "could not specialize proc `{}` because its syntax is incomplete",
                    source_location.head.name
                ),
                Some(specialization_use.call_span),
            ));
            continue;
        };
        let next_decl_id = next_decl_ids.entry(source_location.source).or_insert(0);
        let request = specialization_registration_request(
            &source_location.head,
            source_syntax,
            specialization_use.type_args.clone(),
            ysa_sema::DeclId(*next_decl_id),
            specialization_use.call_span,
        );
        *next_decl_id += 1;
        let RegistrationRequest::Specialization {
            mut head, syntax, ..
        } = request
        else {
            diagnostics.push(Diagnostic::error(
                "internal error: specialization request did not produce a proc".to_string(),
                Some(specialization_use.call_span),
            ));
            continue;
        };
        let analysis_head = instantiate_proc_head_with_type_args_full(
            &source_location.head,
            specialization_use.instantiated.clone(),
            &specialization_use.type_args,
        );
        let (resolved_head, generated_type_diagnostics) =
            collect_generated_type_decls_for_specialization(
                db,
                source_location.source,
                &analysis_head,
                &syntax,
                reified_generated_decls,
            );
        diagnostics.extend(generated_type_diagnostics);
        if let Some(resolved_head) = resolved_head {
            for param in &mut head.params {
                if let Some(resolved_param) = resolved_head
                    .params
                    .iter()
                    .find(|candidate| candidate.binding.name == param.binding.name)
                {
                    param.binding.ty = resolved_param.binding.ty.clone();
                }
            }
            head.return_type = resolved_head.return_type;
        }
        head.canonical_path = specialization_use.instantiated.clone();
        let mut analysis_head = analysis_head;
        analysis_head.canonical_path = head.canonical_path.clone();
        reified_specializations.push(ReifiedSpecialization {
            source: specialization_use.source.clone(),
            instantiated: specialization_use.instantiated.clone(),
            owner: source_location.source,
            decl_id: head.decl_id,
            call_span: specialization_use.call_span,
        });
        proc_locations.insert(
            specialization_use.instantiated.clone(),
            ProcLocation {
                source: source_location.source,
                decl_index: usize::MAX,
                head: Arc::new(head),
                analysis_head: Some(Arc::new(analysis_head)),
                generated_syntax: Some(Arc::new(syntax)),
                origin_source: Some(source_location.source),
            },
        );
        queue.push_back(specialization_use.instantiated.clone());
    }
    diagnostics
}

fn collect_generated_type_decls_for_specialization(
    db: &dyn Db,
    source: SourceProgram,
    head: &ysa_sema::ProcHead,
    syntax: &ysa_syntax::ProcSyntax,
    reified_generated_decls: &mut Vec<ReifiedGeneratedDecl>,
) -> (Option<ysa_sema::ProcHead>, Vec<Diagnostic>) {
    let parsed = super::parse_query(db, source);
    let declared = super::declared_module_query(db, source);
    let imported_modules = imported_source_programs_recursive(db, source)
        .into_iter()
        .map(|import_source| {
            (
                super::parse_query(db, import_source),
                super::declared_module_query(db, import_source),
            )
        })
        .collect::<Vec<_>>();
    let imported_inputs = imported_modules
        .iter()
        .map(|(parsed, declared)| ComptimeModuleInput {
            module: &parsed.module,
            declared,
        })
        .collect::<Vec<_>>();
    let collected = collect_registration_requests_for_proc_with_modules(
        syntax,
        head,
        ComptimeModuleInput {
            module: &parsed.module,
            declared: &declared,
        },
        &imported_inputs,
    );
    let elaborated = elaborate_declared_module_with_requests(&declared, collected.requests);
    let generated_heads = elaborated_heads(&elaborated.module);
    let resolved_head = resolve_proc_head_syntax_types(
        syntax,
        head,
        &generated_heads,
        &super::imported_module_registry_query(db, source),
    );
    let typed = ysa_sema::typecheck_elaborated_module_headers(
        &parsed.module,
        &elaborated.module,
        &super::imported_module_registry_query(db, source),
    );
    for decl in typed.module.decls {
        if !matches!(decl, Decl::Struct(_)) {
            continue;
        }
        if reified_generated_decls.iter().any(|existing| {
            existing.owner == source
                && decl_canonical_path(&existing.decl) == decl_canonical_path(&decl)
        }) {
            continue;
        }
        reified_generated_decls.push(ReifiedGeneratedDecl {
            owner: source,
            decl,
        });
    }
    let mut diagnostics = collected.diagnostics;
    diagnostics.extend(elaborated.diagnostics);
    diagnostics.extend(typed.diagnostics);
    (Some(resolved_head), diagnostics)
}

fn instantiate_proc_head_with_type_args_full(
    head: &ysa_sema::ProcHead,
    canonical_path: CanonicalPath,
    type_args: &[(String, ysa_sema::Type)],
) -> ysa_sema::ProcHead {
    let mut instantiated = head.clone();
    instantiated.canonical_path = canonical_path;
    for param in &mut instantiated.params {
        param.binding.ty = substitute_type_args(&param.binding.ty, type_args);
    }
    instantiated.return_type = substitute_type_args(&instantiated.return_type, type_args);
    instantiated
}

fn collect_called_proc_paths(
    block: &ysa_sema::Block,
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
) {
    for statement in &block.statements {
        collect_called_proc_paths_from_stmt(statement, proc_locations, queue);
    }
}

fn collect_called_proc_paths_from_stmt(
    statement: &Stmt,
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
) {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, queue);
        }
        Stmt::Match { value, arms, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, queue);
            for arm in arms {
                collect_called_proc_paths(&arm.block, proc_locations, queue);
            }
        }
        Stmt::For(statement) => {
            match &statement.source {
                ysa_sema::ForSource::Slice { value, .. } => {
                    collect_called_proc_paths_from_expr(value, proc_locations, queue);
                }
                ysa_sema::ForSource::Range { start, end, .. } => {
                    collect_called_proc_paths_from_expr(start, proc_locations, queue);
                    collect_called_proc_paths_from_expr(end, proc_locations, queue);
                }
            }
            collect_called_proc_paths(&statement.body, proc_locations, queue);
        }
        Stmt::While(statement) => {
            collect_called_proc_paths_from_expr(&statement.condition, proc_locations, queue);
            collect_called_proc_paths(&statement.body, proc_locations, queue);
        }
        Stmt::Defer(block) => {
            collect_called_proc_paths(block, proc_locations, queue);
        }
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                collect_called_proc_paths_from_expr(value, proc_locations, queue);
            }
        }
        Stmt::Expr(expr) => collect_called_proc_paths_from_expr(expr, proc_locations, queue),
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

fn collect_called_proc_paths_from_expr(
    expr: &ysa_sema::Expr,
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
) {
    if let Some(Value::ProcRef { canonical_path, .. }) = expr.const_value.as_ref()
        && proc_locations.contains_key(canonical_path)
    {
        queue.push_back(canonical_path.clone());
    }
    match &expr.kind {
        ysa_sema::ExprKind::Call(callee, args) => {
            if let Some(path) = expr
                .resolved_to
                .as_ref()
                .and_then(|resolved| resolved.canonical_path.as_ref())
                .or_else(|| {
                    callee
                        .resolved_to
                        .as_ref()
                        .and_then(|resolved| resolved.canonical_path.as_ref())
                })
            {
                let lookup_path = canonical_path_without_instantiation(path);
                if proc_locations.contains_key(path) || proc_locations.contains_key(&lookup_path) {
                    queue.push_back(path.clone());
                }
            }
            collect_called_proc_paths_from_expr(callee, proc_locations, queue);
            for arg in args {
                collect_called_proc_paths_from_expr(arg, proc_locations, queue);
            }
        }
        ysa_sema::ExprKind::AddressOf(inner)
        | ysa_sema::ExprKind::Not(inner)
        | ysa_sema::ExprKind::Deref(inner)
        | ysa_sema::ExprKind::Try(inner)
        | ysa_sema::ExprKind::OptionSome(inner)
        | ysa_sema::ExprKind::ErrorUnionOk(inner)
        | ysa_sema::ExprKind::ErrorUnionErr(inner)
        | ysa_sema::ExprKind::Field(inner, _) => {
            collect_called_proc_paths_from_expr(inner, proc_locations, queue);
        }
        ysa_sema::ExprKind::SliceIndex(lhs, rhs)
        | ysa_sema::ExprKind::OrElse(lhs, rhs)
        | ysa_sema::ExprKind::Binary(lhs, _, rhs)
        | ysa_sema::ExprKind::Compare(lhs, _, rhs) => {
            collect_called_proc_paths_from_expr(lhs, proc_locations, queue);
            collect_called_proc_paths_from_expr(rhs, proc_locations, queue);
        }
        ysa_sema::ExprKind::SliceRange { base, start, end } => {
            collect_called_proc_paths_from_expr(base, proc_locations, queue);
            collect_called_proc_paths_from_expr(start, proc_locations, queue);
            if let Some(end) = end {
                collect_called_proc_paths_from_expr(end, proc_locations, queue);
            }
        }
        ysa_sema::ExprKind::Catch { expr, block, .. } => {
            collect_called_proc_paths_from_expr(expr, proc_locations, queue);
            collect_called_proc_paths(block, proc_locations, queue);
        }
        ysa_sema::ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                collect_called_proc_paths_from_expr(&field.value, proc_locations, queue);
            }
        }
        ysa_sema::ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                collect_called_proc_paths_from_expr(value, proc_locations, queue);
            }
        }
        ysa_sema::ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                collect_called_proc_paths_from_expr(value, proc_locations, queue);
            }
        }
        ysa_sema::ExprKind::Int(_)
        | ysa_sema::ExprKind::Float(_)
        | ysa_sema::ExprKind::Bool(_)
        | ysa_sema::ExprKind::String(_)
        | ysa_sema::ExprKind::StructTypeLiteral(_)
        | ysa_sema::ExprKind::OptionNone
        | ysa_sema::ExprKind::Name(_)
        | ysa_sema::ExprKind::InferredMember(_)
        | ysa_sema::ExprKind::Builtin(_) => {}
    }
}
