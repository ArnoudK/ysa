use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    sync::Arc,
};

mod ide;

pub use ide::{
    CompletionItem, DefinitionLocation, HoverInfo, LineColumn, LocatedDiagnostic, LspWorkspace,
    SourceRange,
};
use ide::{display_type, display_value, locate_diagnostic};
use salsa::Setter;
use ysa_diagnostics::{Diagnostic, SourceFile, Span};
use ysa_midend::optimize;
use ysa_mir::{MirModule, lower_to_mir_with_imports};
use ysa_sema::{
    CanonicalPath, ComptimeModuleInput, Decl, DeclHead, DeclaredModule, ElaboratedModule,
    ElaborationResult, Expr, ExprFact, GeneratedDeclSyntax, ModuleKey, ModuleRegistry, ParamMode,
    ProcBodyResult, ProcHead, RequestCollectionResult, SemanticModule, Stmt, StructTable, Type,
    TypeReference, TypedModule, Value, analyze_proc_body, build_declared_module,
    builtin_module_registry, collect_registration_requests_with_modules, collect_struct_table,
    collect_struct_table_from_heads, collect_type_references_with_heads,
    elaborate_declared_module_with_requests, elaborated_heads,
    instantiate_proc_syntax_with_type_args, source_module_decl_table, source_module_info,
    standard_library_source_path, substitute_type_args, typecheck_elaborated_module,
    typecheck_elaborated_module_headers, validate_semantic_module,
};
use ysa_syntax::{ModuleSyntax, ParseResult, parse};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(pub u32);

#[derive(Clone, Debug)]
pub struct QueryResult<T> {
    pub value: Arc<T>,
    pub diagnostics: Vec<Diagnostic>,
}

#[salsa::input]
struct SourceProgram {
    path: String,
    text: String,
}

#[salsa::input]
struct SourceCatalog {
    generation: u32,
}

#[salsa::tracked]
fn parse_query(db: &dyn Db, source: SourceProgram) -> Arc<ParseResult> {
    Arc::new(parse(&source.text(db)))
}

#[salsa::tracked]
fn struct_table_query(db: &dyn Db, source: SourceProgram) -> Arc<StructTable> {
    let parsed = parse_query(db, source);
    Arc::new(collect_struct_table(&parsed.module))
}

#[salsa::tracked]
fn decl_heads_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<DeclHead>> {
    Arc::new(declared_module_query(db, source).source_heads.clone())
}

#[salsa::tracked]
fn declared_module_query(db: &dyn Db, source: SourceProgram) -> Arc<DeclaredModule> {
    let parsed = parse_query(db, source);
    Arc::new(build_declared_module(
        &parsed.module,
        ModuleKey::SourcePath(source.path(db)),
    ))
}

#[salsa::tracked]
fn registration_requests_query(db: &dyn Db, source: SourceProgram) -> Arc<RequestCollectionResult> {
    let parsed = parse_query(db, source);
    let declared = declared_module_query(db, source);
    let imported_modules = imported_source_programs_recursive(db, source)
        .into_iter()
        .map(|import_source| {
            (
                parse_query(db, import_source),
                declared_module_query(db, import_source),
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
    Arc::new(collect_registration_requests_with_modules(
        ComptimeModuleInput {
            module: &parsed.module,
            declared: &declared,
        },
        &imported_inputs,
    ))
}

#[salsa::tracked]
fn elaborated_module_query(db: &dyn Db, source: SourceProgram) -> Arc<ElaborationResult> {
    let declared = declared_module_query(db, source);
    let requests = registration_requests_query(db, source);
    Arc::new(elaborate_declared_module_with_requests(
        &declared,
        requests.requests.clone(),
    ))
}

#[salsa::tracked]
fn proc_body_query(db: &dyn Db, source: SourceProgram, proc_index: u32) -> Arc<ProcBodyResult> {
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let typed = typed_module_query(db, source);
    let syntax_heads = elaborated_heads(&elaborated.module);
    let heads = semantic_module_heads(&typed.module);
    let mut struct_table = collect_struct_table_from_heads(&heads);
    let decl_table = source_module_decl_table(&typed.module);
    let module_registry = imported_module_registry_query(db, source);
    for module in module_registry.values() {
        for info in module.structs.iter() {
            struct_table.insert(info.clone());
        }
    }
    let Some(head) = heads.get(proc_index as usize).and_then(|head| match head {
        DeclHead::Proc(head) => Some(head),
        DeclHead::Const(_) => None,
        DeclHead::Protocol(_) => None,
        DeclHead::Struct(_) => None,
    }) else {
        return Arc::new(missing_proc_body_result(
            proc_index,
            None,
            format!("internal error: expected proc head at index {proc_index}"),
        ));
    };
    let Some(proc_syntax) = proc_syntax_for_head(
        &parsed.module,
        &elaborated.module,
        &syntax_heads,
        proc_index,
        head,
    ) else {
        return Arc::new(empty_proc_body_for_head(
            head,
            Diagnostic::error(
                format!(
                    "could not analyze proc `{}` because its syntax is incomplete",
                    head.name
                ),
                Some(head.definition_span),
            ),
        ));
    };
    let head_refs = heads.iter().collect::<Vec<_>>();
    if !head.comptime
        && head
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        return Arc::new(ProcBodyResult {
            proc: ysa_sema::ProcDecl {
                decl_id: head.decl_id,
                container_id: head.container_id,
                canonical_path: head.canonical_path.clone(),
                name: head.name.clone(),
                definition_span: head.definition_span,
                note: head.note.clone(),
                comptime: head.comptime,
                params: head.params.clone(),
                return_type: head.return_type.clone(),
                body: ysa_sema::Block {
                    statements: Vec::new(),
                },
            },
            expr_facts: Vec::new(),
            diagnostics: Vec::new(),
        });
    }
    Arc::new(analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    ))
}

fn semantic_module_heads(module: &SemanticModule) -> Vec<DeclHead> {
    module
        .decls
        .iter()
        .map(|decl| match decl {
            Decl::Struct(item) => DeclHead::Struct(item.clone()),
            Decl::Protocol(item) => DeclHead::Protocol(item.clone()),
            Decl::Const(item) => DeclHead::Const(ysa_sema::ConstHead {
                decl_id: item.decl_id,
                container_id: item.container_id,
                canonical_path: item.canonical_path.clone(),
                name: item.name.clone(),
                definition_span: item.definition_span,
                note: item.note.clone(),
            }),
            Decl::Proc(item) => DeclHead::Proc(ProcHead {
                decl_id: item.decl_id,
                container_id: item.container_id,
                canonical_path: item.canonical_path.clone(),
                name: item.name.clone(),
                definition_span: item.definition_span,
                note: item.note.clone(),
                comptime: item.comptime,
                params: item.params.clone(),
                return_type: item.return_type.clone(),
            }),
        })
        .collect()
}

fn instantiated_proc_body(
    db: &dyn Db,
    source: SourceProgram,
    proc_index: u32,
    instantiated_path: CanonicalPath,
    type_args: Vec<(String, Type)>,
) -> Arc<ProcBodyResult> {
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let typed = typed_module_query(db, source);
    let heads = elaborated_heads(&elaborated.module);
    let mut struct_table = collect_struct_table_from_heads(&heads);
    let decl_table = source_module_decl_table(&typed.module);
    let module_registry = imported_module_registry_query(db, source);
    for module in module_registry.values() {
        for info in module.structs.iter() {
            struct_table.insert(info.clone());
        }
    }
    let Some(head) = heads.get(proc_index as usize).and_then(|head| match head {
        DeclHead::Proc(head) => Some(head),
        DeclHead::Const(_) => None,
        DeclHead::Protocol(_) => None,
        DeclHead::Struct(_) => None,
    }) else {
        return Arc::new(missing_proc_body_result(
            proc_index,
            None,
            format!("internal error: expected proc head at index {proc_index}"),
        ));
    };
    let Some(proc_syntax) =
        proc_syntax_for_head(&parsed.module, &elaborated.module, &heads, proc_index, head)
    else {
        return Arc::new(empty_proc_body_for_head(
            head,
            Diagnostic::error(
                format!(
                    "could not analyze proc `{}` because its syntax is incomplete",
                    head.name
                ),
                Some(head.definition_span),
            ),
        ));
    };
    let instantiated_syntax =
        instantiate_proc_syntax_with_type_args(proc_syntax, head, &type_args, head.definition_span);
    let instantiated_head = instantiate_proc_head(head, instantiated_path, &type_args);
    let head_refs = heads.iter().collect::<Vec<_>>();
    Arc::new(analyze_proc_body(
        &instantiated_syntax,
        &instantiated_head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    ))
}

fn generated_proc_body(
    db: &dyn Db,
    location: &ProcLocation,
    proc_syntax: &ysa_syntax::ProcSyntax,
    canonical_path: CanonicalPath,
    origin_source: SourceProgram,
) -> Arc<ProcBodyResult> {
    let owner_typed = typed_module_query(db, location.source);
    let origin_typed = typed_module_query(db, origin_source);
    let origin_heads = semantic_module_heads(&origin_typed.module);
    let owner_heads = semantic_module_heads(&owner_typed.module);
    let mut struct_table = collect_struct_table_from_heads(origin_heads.iter());
    for info in collect_struct_table_from_heads(owner_heads.iter()).iter() {
        struct_table.insert(info.clone());
    }
    let decl_table = source_module_decl_table(&origin_typed.module);
    let module_registry = imported_module_registry_query(db, origin_source);
    for module in module_registry.values() {
        for info in module.structs.iter() {
            struct_table.insert(info.clone());
        }
    }
    let mut head = location.head.clone();
    head.canonical_path = canonical_path;
    let generated_head = DeclHead::Proc(head.clone());
    let mut head_refs = vec![&generated_head];
    head_refs.extend(origin_heads.iter());
    let owner_head_refs = owner_heads.iter().collect::<Vec<_>>();
    head_refs.extend(owner_head_refs);
    Arc::new(analyze_proc_body(
        proc_syntax,
        &head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    ))
}

fn empty_proc_body_for_head(head: &ProcHead, diagnostic: Diagnostic) -> ProcBodyResult {
    ProcBodyResult {
        proc: ysa_sema::ProcDecl {
            decl_id: head.decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            name: head.name.clone(),
            definition_span: head.definition_span,
            note: head.note.clone(),
            comptime: head.comptime,
            params: head.params.clone(),
            return_type: head.return_type.clone(),
            body: ysa_sema::Block {
                statements: Vec::new(),
            },
        },
        expr_facts: Vec::new(),
        diagnostics: vec![diagnostic],
    }
}

fn missing_proc_body_result(
    proc_index: u32,
    span: Option<Span>,
    message: String,
) -> ProcBodyResult {
    ProcBodyResult {
        proc: ysa_sema::ProcDecl {
            decl_id: ysa_sema::DeclId(proc_index),
            container_id: ysa_sema::ContainerId(0),
            canonical_path: CanonicalPath {
                module: ModuleKey::Synthetic("missing-proc".to_string()),
                segments: vec![format!("proc#{proc_index}")],
                instantiation: None,
            },
            name: format!("proc#{proc_index}"),
            definition_span: span.unwrap_or(Span { start: 0, end: 0 }),
            note: None,
            comptime: false,
            params: Vec::new(),
            return_type: Type::Unknown,
            body: ysa_sema::Block {
                statements: Vec::new(),
            },
        },
        expr_facts: Vec::new(),
        diagnostics: vec![Diagnostic::error(message, span)],
    }
}

#[salsa::tracked]
fn proc_expr_facts_query(
    db: &dyn Db,
    source: SourceProgram,
    proc_index: u32,
) -> Arc<Vec<ExprFact>> {
    Arc::new(proc_body_query(db, source, proc_index).expr_facts.clone())
}

#[salsa::tracked]
fn comptime_value_query(
    db: &dyn Db,
    source: SourceProgram,
    proc_index: u32,
    expr_id: u32,
) -> Arc<Option<Value>> {
    let expr_facts = proc_expr_facts_query(db, source, proc_index);
    Arc::new(
        expr_facts
            .iter()
            .find(|fact| fact.expr_id.0 == expr_id)
            .and_then(|fact| fact.const_value.clone()),
    )
}

#[salsa::tracked]
fn typed_module_query(db: &dyn Db, source: SourceProgram) -> Arc<TypedModule> {
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let typed = typecheck_elaborated_module_headers(
        &parsed.module,
        &elaborated.module,
        &imported_module_registry_query(db, source),
    );
    let semantic_diagnostics = validate_semantic_module(&typed.module);
    Arc::new(TypedModule {
        diagnostics: [
            elaborated.diagnostics.clone(),
            typed.diagnostics.clone(),
            semantic_diagnostics,
        ]
        .concat(),
        module: typed.module,
    })
}

#[salsa::tracked]
fn full_typed_module_query(db: &dyn Db, source: SourceProgram) -> Arc<TypedModule> {
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let typed = typecheck_elaborated_module(
        &parsed.module,
        &elaborated.module,
        &imported_module_registry_query(db, source),
    );
    let semantic_diagnostics = validate_semantic_module(&typed.module);
    Arc::new(TypedModule {
        diagnostics: [
            elaborated.diagnostics.clone(),
            typed.diagnostics.clone(),
            semantic_diagnostics,
        ]
        .concat(),
        module: typed.module,
    })
}

#[salsa::tracked]
fn source_module_info_query(db: &dyn Db, source: SourceProgram) -> Arc<ysa_sema::ModuleInfo> {
    let typed = typed_module_query(db, source);
    Arc::new(source_module_info(&typed.module))
}

#[salsa::tracked]
fn imported_module_registry_query(db: &dyn Db, source: SourceProgram) -> Arc<ModuleRegistry> {
    let mut registry = builtin_module_registry();
    for import_source in imported_source_programs_recursive(db, source) {
        let module_path = declared_module_query(db, import_source)
            .canonical_path
            .clone();
        registry.insert(
            module_path,
            (*source_module_info_query(db, import_source)).clone(),
        );
    }
    Arc::new(registry)
}

#[salsa::tracked]
fn type_references_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<TypeReference>> {
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let heads = elaborated_heads(&elaborated.module);
    let struct_table = collect_struct_table_from_heads(heads.iter());
    Arc::new(collect_type_references_with_heads(
        &parsed.module,
        &struct_table,
        heads.iter(),
    ))
}

#[salsa::tracked]
fn mir_query(db: &dyn Db, source: SourceProgram) -> Arc<MirModule> {
    let modules = reachable_typed_modules_query(db, source);
    let typed = modules
        .iter()
        .find(|module| module.source == source)
        .map(|module| module.typed.clone())
        .unwrap_or_else(|| typed_module_query(db, source));
    let imported_modules = modules
        .iter()
        .filter(|module| module.source != source)
        .map(|module| module.typed.clone())
        .collect::<Vec<_>>();
    let mut mir = lower_to_mir_with_imports(
        &typed.module,
        imported_modules.iter().map(|module| &module.module),
    );
    mir.line_starts = compute_line_starts(&source.text(db));
    Arc::new(optimize(mir))
}

#[derive(Clone, PartialEq, Eq)]
struct ReachableTypedModule {
    source: SourceProgram,
    typed: Arc<TypedModule>,
}

#[derive(Clone)]
struct ProcLocation {
    source: SourceProgram,
    decl_index: usize,
    head: ysa_sema::ProcHead,
    generated_syntax: Option<ysa_syntax::ProcSyntax>,
    origin_source: Option<SourceProgram>,
}

#[salsa::tracked]
fn reachable_typed_modules_query(
    db: &dyn Db,
    root: SourceProgram,
) -> Arc<Vec<ReachableTypedModule>> {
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
    let proc_locations = headers
        .iter()
        .flat_map(|(source, typed)| {
            let elaborated = elaborated_modules.get(source);
            let source_by_module_key = source_by_module_key.clone();
            typed
                .module
                .decls
                .iter()
                .enumerate()
                .filter_map(move |(decl_index, decl)| match decl {
                    Decl::Proc(proc) if !proc.comptime => {
                        let generated = elaborated.and_then(|elaborated| {
                            elaborated
                                .module
                                .generated_decls
                                .iter()
                                .find(|decl| decl.canonical_path == proc.canonical_path)
                        });
                        let generated_syntax = generated.and_then(|decl| match &decl.syntax {
                            Some(GeneratedDeclSyntax::Proc(syntax)) => Some(syntax.clone()),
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
                            head: ysa_sema::ProcHead {
                                decl_id: proc.decl_id,
                                container_id: proc.container_id,
                                canonical_path: proc.canonical_path.clone(),
                                name: proc.name.clone(),
                                definition_span: proc.definition_span,
                                note: proc.note.clone(),
                                comptime: proc.comptime,
                                params: proc.params.clone(),
                                return_type: proc.return_type.clone(),
                            },
                                generated_syntax,
                                origin_source,
                            },
                        ))
                    }
                    Decl::Proc(_) | Decl::Const(_) | Decl::Protocol(_) | Decl::Struct(_) => None,
                })
        })
        .collect::<HashMap<_, _>>();

    let mut queue = VecDeque::new();
    let mut instantiations = HashMap::<CanonicalPath, Vec<(String, Type)>>::new();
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
                syntax,
                path.clone(),
                location.origin_source.unwrap_or(location.source),
            )
        } else if path.instantiation.is_some() {
            let type_args = instantiations.get(&path).cloned().unwrap_or_default();
            instantiated_proc_body(
                db,
                location.source,
                location.decl_index as u32,
                path.clone(),
                type_args,
            )
        } else {
            proc_body_query(db, location.source, location.decl_index as u32)
        };
        collect_called_proc_paths(
            &body.proc.body,
            &proc_locations,
            &mut queue,
            &mut instantiations,
        );
        body_diagnostics
            .entry(location.source)
            .or_default()
            .extend(body.diagnostics.clone());
        bodies.insert(path, body.proc.clone());
    }

    Arc::new(
        headers
            .into_iter()
            .map(|(source, typed)| ReachableTypedModule {
                source,
                typed: Arc::new(TypedModule {
                    diagnostics: dedup_diagnostics(
                        [
                            typed.diagnostics.clone(),
                            body_diagnostics.remove(&source).unwrap_or_default(),
                        ]
                        .concat(),
                    ),
                    module: module_with_reachable_proc_bodies(&typed.module, &bodies),
                }),
            })
            .collect(),
    )
}

fn canonical_path_without_instantiation(path: &CanonicalPath) -> CanonicalPath {
    let mut base = path.clone();
    base.instantiation = None;
    base
}

fn instantiate_proc_head(
    head: &ysa_sema::ProcHead,
    canonical_path: CanonicalPath,
    type_args: &[(String, Type)],
) -> ysa_sema::ProcHead {
    ysa_sema::ProcHead {
        decl_id: head.decl_id,
        container_id: head.container_id,
        canonical_path,
        name: head.name.clone(),
        definition_span: head.definition_span,
        note: head.note.clone(),
        comptime: false,
        params: head
            .params
            .iter()
            .filter(|param| param.mode == ParamMode::Runtime)
            .map(|param| {
                let mut param = param.clone();
                param.binding.ty = substitute_type_args(&param.binding.ty, type_args);
                param
            })
            .collect(),
        return_type: substitute_type_args(&head.return_type, type_args),
    }
}

fn module_with_reachable_proc_bodies(
    module: &SemanticModule,
    bodies: &HashMap<CanonicalPath, ysa_sema::ProcDecl>,
) -> SemanticModule {
    let mut module = module.clone();
    let existing_proc_paths = module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Proc(proc) => Some(proc.canonical_path.clone()),
            Decl::Protocol(_) | Decl::Const(_) | Decl::Struct(_) => None,
        })
        .collect::<HashSet<_>>();
    module.decls.retain(|decl| match decl {
        Decl::Proc(proc) => bodies.contains_key(&proc.canonical_path),
        Decl::Protocol(_) | Decl::Const(_) | Decl::Struct(_) => true,
    });
    for decl in &mut module.decls {
        if let Decl::Proc(proc) = decl
            && let Some(body) = bodies.get(&proc.canonical_path)
        {
            *proc = body.clone();
        }
    }
    for (path, body) in bodies {
        if path.instantiation.is_some()
            && path.module == module.module_key
            && !existing_proc_paths.contains(path)
        {
            module.decls.push(Decl::Proc(body.clone()));
        }
    }
    module
}

fn collect_called_proc_paths(
    block: &ysa_sema::Block,
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
    instantiations: &mut HashMap<CanonicalPath, Vec<(String, Type)>>,
) {
    for statement in &block.statements {
        collect_called_proc_paths_from_stmt(statement, proc_locations, queue, instantiations);
    }
}

fn collect_called_proc_paths_from_stmt(
    statement: &Stmt,
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
    instantiations: &mut HashMap<CanonicalPath, Vec<(String, Type)>>,
) {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, queue, instantiations);
        }
        Stmt::Match { value, arms, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, queue, instantiations);
            for arm in arms {
                collect_called_proc_paths(&arm.block, proc_locations, queue, instantiations);
            }
        }
        Stmt::For(statement) => {
            match &statement.source {
                ysa_sema::ForSource::Slice { value, .. } => {
                    collect_called_proc_paths_from_expr(
                        value,
                        proc_locations,
                        queue,
                        instantiations,
                    );
                }
                ysa_sema::ForSource::Range { start, end, .. } => {
                    collect_called_proc_paths_from_expr(
                        start,
                        proc_locations,
                        queue,
                        instantiations,
                    );
                    collect_called_proc_paths_from_expr(end, proc_locations, queue, instantiations);
                }
            }
            collect_called_proc_paths(&statement.body, proc_locations, queue, instantiations);
        }
        Stmt::While(statement) => {
            collect_called_proc_paths_from_expr(
                &statement.condition,
                proc_locations,
                queue,
                instantiations,
            );
            collect_called_proc_paths(&statement.body, proc_locations, queue, instantiations);
        }
        Stmt::Defer(block) => {
            collect_called_proc_paths(block, proc_locations, queue, instantiations);
        }
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                collect_called_proc_paths_from_expr(value, proc_locations, queue, instantiations);
            }
        }
        Stmt::Expr(expr) => {
            collect_called_proc_paths_from_expr(expr, proc_locations, queue, instantiations)
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

fn collect_called_proc_paths_from_expr(
    expr: &Expr,
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
    queue: &mut VecDeque<CanonicalPath>,
    instantiations: &mut HashMap<CanonicalPath, Vec<(String, Type)>>,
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
                    if path.instantiation.is_some()
                        && !proc_locations.contains_key(path)
                        && let Some(type_args) =
                            specialization_type_args(path, args, proc_locations)
                    {
                        instantiations.entry(path.clone()).or_insert(type_args);
                    }
                    queue.push_back(path.clone());
                }
            }
            collect_called_proc_paths_from_expr(callee, proc_locations, queue, instantiations);
            for arg in args {
                collect_called_proc_paths_from_expr(arg, proc_locations, queue, instantiations);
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
            collect_called_proc_paths_from_expr(inner, proc_locations, queue, instantiations);
        }
        ysa_sema::ExprKind::SliceIndex(lhs, rhs)
        | ysa_sema::ExprKind::OrElse(lhs, rhs)
        | ysa_sema::ExprKind::Binary(lhs, _, rhs)
        | ysa_sema::ExprKind::Compare(lhs, _, rhs) => {
            collect_called_proc_paths_from_expr(lhs, proc_locations, queue, instantiations);
            collect_called_proc_paths_from_expr(rhs, proc_locations, queue, instantiations);
        }
        ysa_sema::ExprKind::SliceRange { base, start, end } => {
            collect_called_proc_paths_from_expr(base, proc_locations, queue, instantiations);
            collect_called_proc_paths_from_expr(start, proc_locations, queue, instantiations);
            if let Some(end) = end {
                collect_called_proc_paths_from_expr(end, proc_locations, queue, instantiations);
            }
        }
        ysa_sema::ExprKind::Catch { expr, block, .. } => {
            collect_called_proc_paths_from_expr(expr, proc_locations, queue, instantiations);
            collect_called_proc_paths(block, proc_locations, queue, instantiations);
        }
        ysa_sema::ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                collect_called_proc_paths_from_expr(
                    &field.value,
                    proc_locations,
                    queue,
                    instantiations,
                );
            }
        }
        ysa_sema::ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                collect_called_proc_paths_from_expr(value, proc_locations, queue, instantiations);
            }
        }
        ysa_sema::ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                collect_called_proc_paths_from_expr(value, proc_locations, queue, instantiations);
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

fn specialization_type_args(
    path: &CanonicalPath,
    args: &[Expr],
    proc_locations: &HashMap<CanonicalPath, ProcLocation>,
) -> Option<Vec<(String, Type)>> {
    let base_path = canonical_path_without_instantiation(path);
    let location = proc_locations.get(&base_path)?;
    let mut type_args = Vec::new();
    for (param, arg) in location.head.params.iter().zip(args) {
        if param.mode != ParamMode::Comptime {
            continue;
        }
        let Some(Value::Type(ty)) = arg.const_value.as_ref() else {
            return None;
        };
        type_args.push((param.binding.name.clone(), ty.clone()));
    }
    Some(type_args)
}

#[salsa::tracked]
fn mir_diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let diagnostics = reachable_typed_modules_query(db, source)
        .iter()
        .flat_map(|module| module.typed.diagnostics.clone())
        .collect();
    Arc::new(dedup_diagnostics(diagnostics))
}

#[salsa::tracked]
fn diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    let typed = typed_module_query(db, source);
    diagnostics.extend(typed.diagnostics.clone());
    Arc::new(dedup_diagnostics(diagnostics))
}

#[salsa::tracked]
fn full_diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    diagnostics.extend(full_typed_module_query(db, source).diagnostics.clone());
    Arc::new(dedup_diagnostics(diagnostics))
}

fn dedup_diagnostics(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diagnostics.sort_by_key(|diagnostic| {
        (
            diagnostic.span.map(|span| span.start).unwrap_or(usize::MAX),
            diagnostic.message.clone(),
        )
    });
    diagnostics.dedup_by(|left, right| {
        left.severity == right.severity && left.message == right.message && left.span == right.span
    });
    diagnostics
}

fn collect_proc_syntaxes<'a>(module: &'a ModuleSyntax) -> Vec<&'a ysa_syntax::ProcSyntax> {
    let mut procs = Vec::new();
    collect_proc_syntaxes_from_items(&module.items, &mut procs);
    procs
}

fn proc_syntax_for_head<'a>(
    module: &'a ModuleSyntax,
    elaborated: &'a ElaboratedModule,
    heads: &[DeclHead],
    proc_index: u32,
    head: &ProcHead,
) -> Option<&'a ysa_syntax::ProcSyntax> {
    if let Some(generated) = elaborated
        .generated_decls
        .iter()
        .find(|decl| decl.canonical_path == head.canonical_path)
        .and_then(|decl| match &decl.syntax {
            Some(GeneratedDeclSyntax::Proc(syntax)) => Some(syntax),
            Some(GeneratedDeclSyntax::Const(_)) | None => None,
        })
    {
        return Some(generated);
    }
    let proc_position = heads[..proc_index as usize]
        .iter()
        .filter(|head| {
            matches!(head, DeclHead::Proc(proc) if !elaborated.generated_decls.iter().any(|decl| decl.canonical_path == proc.canonical_path))
        })
        .count();
    collect_proc_syntaxes(module).get(proc_position).copied()
}

fn collect_import_paths(db: &dyn Db, source: SourceProgram) -> Vec<String> {
    let mut imports = Vec::new();
    collect_import_paths_from_items(
        &parse_query(db, source).module.items,
        &source.path(db),
        &mut imports,
    );
    imports.sort();
    imports.dedup();
    imports
}

fn imported_source_programs(db: &dyn Db, source: SourceProgram) -> Vec<SourceProgram> {
    let catalog = db.source_catalog();
    let _ = catalog.generation(db);
    collect_import_paths(db, source)
        .into_iter()
        .filter_map(|import_path| {
            db.all_sources()
                .into_iter()
                .find(|candidate| candidate.path(db) == import_path)
        })
        .collect()
}

fn imported_source_programs_recursive(db: &dyn Db, source: SourceProgram) -> Vec<SourceProgram> {
    let mut visited = HashMap::new();
    let mut ordered = Vec::new();
    collect_imported_source_programs_recursive(db, source, &mut visited, &mut ordered);
    ordered
}

fn collect_imported_source_programs_recursive(
    db: &dyn Db,
    source: SourceProgram,
    visited: &mut HashMap<String, ()>,
    ordered: &mut Vec<SourceProgram>,
) {
    for import_source in imported_source_programs(db, source) {
        let path = import_source.path(db);
        if visited.insert(path.clone(), ()).is_some() {
            continue;
        }
        ordered.push(import_source);
        collect_imported_source_programs_recursive(db, import_source, visited, ordered);
    }
}

fn collect_import_paths_from_items(
    items: &[ysa_syntax::ItemSyntax],
    current_path: &str,
    imports: &mut Vec<String>,
) {
    for item in items {
        match item {
            ysa_syntax::ItemSyntax::Directive(item) => {
                collect_import_paths_from_expr(&item.expr, current_path, imports);
            }
            ysa_syntax::ItemSyntax::Proc(proc) => {
                for statement in &proc.body.statements {
                    collect_import_paths_from_stmt(statement, current_path, imports);
                }
            }
            ysa_syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let ysa_syntax::StructMemberSyntax::Item(item) = member {
                        collect_import_paths_from_items(
                            std::slice::from_ref(item),
                            current_path,
                            imports,
                        );
                    }
                }
            }
            ysa_syntax::ItemSyntax::Const(item) => {
                collect_import_paths_from_expr(&item.value, current_path, imports);
            }
            ysa_syntax::ItemSyntax::Tag(_)
            | ysa_syntax::ItemSyntax::Error(_)
            | ysa_syntax::ItemSyntax::Protocol(_) => {}
        }
    }
}

fn collect_import_paths_from_stmt(
    statement: &ysa_syntax::StmtSyntax,
    current_path: &str,
    imports: &mut Vec<String>,
) {
    match statement {
        ysa_syntax::StmtSyntax::Binding(binding) => {
            collect_import_paths_from_expr(&binding.value, current_path, imports);
        }
        ysa_syntax::StmtSyntax::Assign(assign) => {
            collect_import_paths_from_place(&assign.target, current_path, imports);
            collect_import_paths_from_expr(&assign.value, current_path, imports);
        }
        ysa_syntax::StmtSyntax::Match(match_stmt) => {
            collect_import_paths_from_expr(&match_stmt.value, current_path, imports);
            for arm in &match_stmt.arms {
                for statement in &arm.block.statements {
                    collect_import_paths_from_stmt(statement, current_path, imports);
                }
            }
        }
        ysa_syntax::StmtSyntax::For(for_stmt) => {
            match &for_stmt.source {
                ysa_syntax::ForSourceSyntax::Expr(expr) => {
                    collect_import_paths_from_expr(expr, current_path, imports);
                }
                ysa_syntax::ForSourceSyntax::Range { start, end, .. } => {
                    collect_import_paths_from_expr(start, current_path, imports);
                    collect_import_paths_from_expr(end, current_path, imports);
                }
            }
            for statement in &for_stmt.body.statements {
                collect_import_paths_from_stmt(statement, current_path, imports);
            }
        }
        ysa_syntax::StmtSyntax::While(while_stmt) => {
            collect_import_paths_from_expr(&while_stmt.condition, current_path, imports);
            for statement in &while_stmt.body.statements {
                collect_import_paths_from_stmt(statement, current_path, imports);
            }
        }
        ysa_syntax::StmtSyntax::Defer(block) => {
            for statement in &block.statements {
                collect_import_paths_from_stmt(statement, current_path, imports);
            }
        }
        ysa_syntax::StmtSyntax::Give(expr)
        | ysa_syntax::StmtSyntax::Expr(expr)
        | ysa_syntax::StmtSyntax::Return(Some(expr)) => {
            collect_import_paths_from_expr(expr, current_path, imports);
        }
        ysa_syntax::StmtSyntax::Return(None) => {}
        ysa_syntax::StmtSyntax::Break(_) | ysa_syntax::StmtSyntax::Continue(_) => {}
    }
}

fn collect_import_paths_from_place(
    place: &ysa_syntax::PlaceSyntax,
    current_path: &str,
    imports: &mut Vec<String>,
) {
    for projection in &place.projections {
        if let ysa_syntax::PlaceProjectionSyntax::Index(index, _) = projection {
            collect_import_paths_from_expr(index, current_path, imports);
        }
    }
}

fn collect_import_paths_from_expr(
    expr: &ysa_syntax::ExprSyntax,
    current_path: &str,
    imports: &mut Vec<String>,
) {
    match expr {
        ysa_syntax::ExprSyntax::Call(callee, args) => {
            if let ysa_syntax::ExprSyntax::Builtin(builtin) = callee.as_ref()
                && builtin.name == "import"
                && let [ysa_syntax::ExprSyntax::String(path, _)] = args.as_slice()
            {
                if path == "std" {
                    imports.push(standard_library_source_path());
                } else if path.starts_with('.') && path.ends_with(".ysa") {
                    imports.push(normalize_relative_import_path(current_path, path));
                }
            }
            collect_import_paths_from_expr(callee, current_path, imports);
            for arg in args {
                collect_import_paths_from_expr(arg, current_path, imports);
            }
        }
        ysa_syntax::ExprSyntax::Field(base, _) => {
            collect_import_paths_from_expr(base, current_path, imports);
        }
        ysa_syntax::ExprSyntax::Type(_) => {}
        ysa_syntax::ExprSyntax::Index(base, index, _) => {
            collect_import_paths_from_expr(base, current_path, imports);
            collect_import_paths_from_expr(index, current_path, imports);
        }
        ysa_syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => {
            collect_import_paths_from_expr(base, current_path, imports);
            collect_import_paths_from_expr(start, current_path, imports);
            if let Some(end) = end {
                collect_import_paths_from_expr(end, current_path, imports);
            }
        }
        ysa_syntax::ExprSyntax::TagValue(callee, value, _) => {
            collect_import_paths_from_expr(callee, current_path, imports);
            if let Some(value) = value {
                collect_import_paths_from_expr(value, current_path, imports);
            }
        }
        ysa_syntax::ExprSyntax::StructValue(_, fields, _) => {
            for field in fields {
                collect_import_paths_from_expr(&field.value, current_path, imports);
            }
        }
        ysa_syntax::ExprSyntax::ArrayValue(values, _) => {
            for value in values {
                collect_import_paths_from_expr(value, current_path, imports);
            }
        }
        ysa_syntax::ExprSyntax::AddressOf(inner, _)
        | ysa_syntax::ExprSyntax::Not(inner, _)
        | ysa_syntax::ExprSyntax::Deref(inner, _)
        | ysa_syntax::ExprSyntax::Try(inner, _)
        | ysa_syntax::ExprSyntax::Neg(inner, _) => {
            collect_import_paths_from_expr(inner, current_path, imports);
        }
        ysa_syntax::ExprSyntax::Builtin(_) => {}
        ysa_syntax::ExprSyntax::Catch { expr, block, .. } => {
            collect_import_paths_from_expr(expr, current_path, imports);
            for statement in &block.statements {
                collect_import_paths_from_stmt(statement, current_path, imports);
            }
        }
        ysa_syntax::ExprSyntax::OrElse(lhs, rhs, _)
        | ysa_syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
            collect_import_paths_from_expr(lhs, current_path, imports);
            collect_import_paths_from_expr(rhs, current_path, imports);
        }
        ysa_syntax::ExprSyntax::Name(_)
        | ysa_syntax::ExprSyntax::InferredMember(_)
        | ysa_syntax::ExprSyntax::Int(_, _)
        | ysa_syntax::ExprSyntax::Float(_, _)
        | ysa_syntax::ExprSyntax::Bool(_, _)
        | ysa_syntax::ExprSyntax::String(_, _)
        | ysa_syntax::ExprSyntax::StructType(_, _) => {}
    }
}

fn normalize_relative_import_path(current_path: &str, target: &str) -> String {
    let current_path = std::path::Path::new(current_path);
    let base_dir = current_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new(""));
    let joined = base_dir.join(target);
    let mut normalized = std::path::PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            std::path::Component::Normal(part) => normalized.push(part),
            std::path::Component::RootDir => normalized.push("/"),
            std::path::Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
        }
    }
    normalized.to_string_lossy().replace('\\', "/")
}

fn collect_proc_syntaxes_from_items<'a>(
    items: &'a [ysa_syntax::ItemSyntax],
    procs: &mut Vec<&'a ysa_syntax::ProcSyntax>,
) {
    for item in items {
        match item {
            ysa_syntax::ItemSyntax::Directive(_) => {}
            ysa_syntax::ItemSyntax::Proc(proc) => procs.push(proc),
            ysa_syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let ysa_syntax::StructMemberSyntax::Item(item) = member {
                        collect_proc_syntaxes_from_items(std::slice::from_ref(item), procs);
                    }
                }
            }
            ysa_syntax::ItemSyntax::Const(_) => {}
            ysa_syntax::ItemSyntax::Tag(_)
            | ysa_syntax::ItemSyntax::Error(_)
            | ysa_syntax::ItemSyntax::Protocol(_) => {}
        }
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, ch) in text.char_indices() {
        if ch == '\n' {
            starts.push(index + 1);
        }
    }
    starts
}

#[salsa::db]
pub(crate) trait Db: salsa::Database {
    fn all_sources(&self) -> Vec<SourceProgram>;
    fn source_catalog(&self) -> SourceCatalog;
}

#[salsa::db]
pub struct Database {
    storage: salsa::Storage<Self>,
    next_source_id: u32,
    source_catalog_generation: u32,
    source_catalog: Option<SourceCatalog>,
    sources: HashMap<SourceId, SourceProgram>,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            storage: salsa::Storage::default(),
            next_source_id: 0,
            source_catalog_generation: 0,
            source_catalog: None,
            sources: HashMap::new(),
        }
    }
}

#[salsa::db]
impl salsa::Database for Database {}

#[salsa::db]
impl Db for Database {
    fn all_sources(&self) -> Vec<SourceProgram> {
        self.sources.values().copied().collect()
    }

    fn source_catalog(&self) -> SourceCatalog {
        self.source_catalog
            .unwrap_or_else(|| panic!("source catalog is not initialized"))
    }
}

impl Database {
    pub fn new() -> Self {
        let mut db = Self::default();
        db.source_catalog = Some(SourceCatalog::new(&db, db.source_catalog_generation));
        db
    }

    pub fn from_source(path: impl Into<String>, text: impl Into<String>) -> (Self, SourceId) {
        let mut db = Self::new();
        db.load_standard_library_sources();
        let source_id = db.insert_source(path, text);
        (db, source_id)
    }

    pub fn insert_source(&mut self, path: impl Into<String>, text: impl Into<String>) -> SourceId {
        let source_id = SourceId(self.next_source_id);
        self.next_source_id += 1;
        let source = SourceProgram::new(self, path.into(), text.into());
        self.sources.insert(source_id, source);
        self.bump_source_catalog();
        source_id
    }

    pub fn update_source(&mut self, source_id: SourceId, text: impl Into<String>) {
        let source = self.lookup_source(source_id);
        source.set_text(self).to(text.into());
    }

    pub fn source(&self, source_id: SourceId) -> SourceFile {
        let source = self.lookup_source(source_id);
        SourceFile::new(source.path(self), source.text(self))
    }

    pub fn source_id_for_path(&self, path: &str) -> Option<SourceId> {
        self.sources
            .iter()
            .find_map(|(source_id, source)| (source.path(self) == path).then_some(*source_id))
    }

    pub fn all_source_ids(&self) -> Vec<SourceId> {
        let mut ids = self.sources.keys().copied().collect::<Vec<_>>();
        ids.sort_by_key(|id| id.0);
        ids
    }

    pub fn parse(&self, source_id: SourceId) -> QueryResult<ModuleSyntax> {
        let source = self.lookup_source(source_id);
        let parsed = parse_query(self, source);
        QueryResult {
            value: Arc::new(parsed.module.clone()),
            diagnostics: parsed.diagnostics.clone(),
        }
    }

    pub fn declared_module(&self, source_id: SourceId) -> QueryResult<DeclaredModule> {
        let source = self.lookup_source(source_id);
        let declared = declared_module_query(self, source);
        QueryResult {
            value: declared,
            diagnostics: parse_query(self, source).diagnostics.clone(),
        }
    }

    pub fn elaborated_module(&self, source_id: SourceId) -> QueryResult<ElaborationResult> {
        let source = self.lookup_source(source_id);
        let elaborated = elaborated_module_query(self, source);
        QueryResult {
            value: elaborated.clone(),
            diagnostics: [
                parse_query(self, source).diagnostics.clone(),
                registration_requests_query(self, source)
                    .diagnostics
                    .clone(),
                elaborated.diagnostics.clone(),
            ]
            .concat(),
        }
    }

    pub fn typed_module(&self, source_id: SourceId) -> QueryResult<TypedModule> {
        let source = self.lookup_source(source_id);
        let typed = typed_module_query(self, source);
        QueryResult {
            value: typed,
            diagnostics: self.diagnostics(source_id),
        }
    }

    pub fn full_typed_module(&self, source_id: SourceId) -> QueryResult<TypedModule> {
        let source = self.lookup_source(source_id);
        let typed = full_typed_module_query(self, source);
        QueryResult {
            value: typed,
            diagnostics: (*full_diagnostics_query(self, source)).clone(),
        }
    }

    pub fn registration_requests(
        &self,
        source_id: SourceId,
    ) -> QueryResult<RequestCollectionResult> {
        let source = self.lookup_source(source_id);
        let requests = registration_requests_query(self, source);
        QueryResult {
            value: requests.clone(),
            diagnostics: [
                parse_query(self, source).diagnostics.clone(),
                requests.diagnostics.clone(),
            ]
            .concat(),
        }
    }

    pub fn mir(&self, source_id: SourceId) -> QueryResult<MirModule> {
        let source = self.lookup_source(source_id);
        QueryResult {
            value: mir_query(self, source),
            diagnostics: mir_diagnostics_query(self, source).as_ref().clone(),
        }
    }

    pub fn mir_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        mir_diagnostics_query(self, source).as_ref().clone()
    }

    pub fn located_mir_diagnostics(&self, source_id: SourceId) -> Vec<LocatedDiagnostic> {
        let source = self.source(source_id);
        self.mir_diagnostics(source_id)
            .into_iter()
            .map(|diagnostic| locate_diagnostic(diagnostic, &source))
            .collect()
    }

    pub fn diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        (*diagnostics_query(self, source)).clone()
    }

    pub fn located_diagnostics(&self, source_id: SourceId) -> Vec<LocatedDiagnostic> {
        let source = self.source(source_id);
        self.diagnostics(source_id)
            .into_iter()
            .map(|diagnostic| locate_diagnostic(diagnostic, &source))
            .collect()
    }

    pub fn full_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        (*full_diagnostics_query(self, source)).clone()
    }

    pub fn located_full_diagnostics(&self, source_id: SourceId) -> Vec<LocatedDiagnostic> {
        let source = self.source(source_id);
        self.full_diagnostics(source_id)
            .into_iter()
            .map(|diagnostic| locate_diagnostic(diagnostic, &source))
            .collect()
    }

    pub fn proc_expr_facts(&self, source_id: SourceId, proc_index: u32) -> Vec<ExprFact> {
        let source = self.lookup_source(source_id);
        (*proc_expr_facts_query(self, source, proc_index)).clone()
    }

    pub fn comptime_value(
        &self,
        source_id: SourceId,
        proc_index: u32,
        expr_id: u32,
    ) -> Option<Value> {
        let source = self.lookup_source(source_id);
        (*comptime_value_query(self, source, proc_index, expr_id)).clone()
    }

    fn load_standard_library_sources(&mut self) {
        let std_path = standard_library_source_path();
        self.load_source_tree_from_disk(&std_path);
    }

    fn load_source_tree_from_disk(&mut self, path: &str) {
        if self.source_id_for_path(path).is_some() {
            return;
        }
        let text = fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("failed to read source `{path}`: {error}"));
        let source_id = self.insert_source(path.to_string(), text.clone());
        for import in collect_import_paths(self, self.lookup_source(source_id)) {
            if self.source_id_for_path(&import).is_none() {
                self.load_source_tree_from_disk(&import);
            }
        }
    }

    fn bump_source_catalog(&mut self) {
        self.source_catalog_generation += 1;
        let generation = self.source_catalog_generation;
        let Some(source_catalog) = self.source_catalog else {
            return;
        };
        source_catalog.set_generation(self).to(generation);
    }

    pub fn definition_at(
        &self,
        source_id: SourceId,
        byte_offset: usize,
    ) -> Option<DefinitionLocation> {
        let source = self.lookup_source(source_id);
        let current_module = ModuleKey::SourcePath(source.path(self));
        let typed = typed_module_query(self, source);
        for decl in &typed.module.decls {
            match decl {
                Decl::Struct(item)
                    if item.definition_span.start <= byte_offset
                        && byte_offset < item.definition_span.end =>
                {
                    return Some(self.definition_location(
                        item.canonical_path.module.clone(),
                        item.definition_span,
                    ));
                }
                Decl::Proc(item)
                    if item.definition_span.start <= byte_offset
                        && byte_offset < item.definition_span.end =>
                {
                    return Some(self.definition_location(
                        item.canonical_path.module.clone(),
                        item.definition_span,
                    ));
                }
                _ => {}
            }
        }
        if let Some(reference) = type_references_query(self, source)
            .iter()
            .find(|reference| {
                reference.span.start <= byte_offset && byte_offset < reference.span.end
            })
        {
            return Some(
                self.definition_location(current_module.clone(), reference.definition_span),
            );
        }
        let heads = decl_heads_query(self, source);
        for (index, head) in heads.iter().enumerate() {
            if matches!(head, DeclHead::Proc(_)) {
                let expr_facts = proc_expr_facts_query(self, source, index as u32);
                if let Some(fact) = expr_facts.iter().find(|fact| {
                    fact.span.start <= byte_offset
                        && byte_offset < fact.span.end
                        && fact.resolved_to.is_some()
                }) {
                    return fact.resolved_to.as_ref().map(|resolved| {
                        self.definition_location(
                            resolved.definition_module.clone(),
                            resolved.definition_span,
                        )
                    });
                }
            }
        }
        None
    }

    pub fn definition_note_at(&self, source_id: SourceId, byte_offset: usize) -> Option<String> {
        let definition = self.definition_at(source_id, byte_offset)?;
        self.find_definition_note_at_location(&definition)
    }

    pub fn completions_at(&self, source_id: SourceId, byte_offset: usize) -> Vec<CompletionItem> {
        let source = self.lookup_source(source_id);
        let source_file = self.source(source_id);
        if let Some(prefix) = builtin_prefix_at(&source_file.text, byte_offset) {
            return builtin_completions(&prefix);
        }
        let heads = decl_heads_query(self, source);
        if let Some(prefix) = inferred_member_prefix_at(&source_file.text, byte_offset) {
            let typed = full_typed_module_query(self, source);
            let module_registry = imported_module_registry_query(self, source);
            let struct_table = completion_struct_table(heads.as_ref(), &module_registry);
            let Some(expected_ty) = expected_type_for_inferred_member(
                &typed.module,
                &module_registry,
                &struct_table,
                byte_offset,
            ) else {
                return Vec::new();
            };
            return tag_variant_completions(&struct_table, &expected_ty, &prefix);
        }
        let local_prefix = identifier_prefix_at(&source_file.text, byte_offset);
        if let Some(context) = member_completion_context(&source_file.text, byte_offset) {
            for (index, head) in heads.iter().enumerate() {
                if matches!(head, DeclHead::Proc(_)) {
                    let expr_facts = proc_expr_facts_query(self, source, index as u32);
                    let Some(base_fact) = expr_facts.iter().rev().find(|fact| {
                        fact.span.start == context.base_start && fact.span.end == context.base_end
                    }) else {
                        continue;
                    };
                    match &base_fact.ty {
                        Type::Module(path) => {
                            let module_registry = imported_module_registry_query(self, source);
                            let Some(module) = module_registry.get(path) else {
                                return Vec::new();
                            };
                            return module
                                .decls
                                .all()
                                .into_iter()
                                .filter(|item| item.name.starts_with(&context.prefix))
                                .map(|item| CompletionItem {
                                    label: item.name.clone(),
                                    detail: Some(display_type(&item.ty)),
                                })
                                .collect();
                        }
                        Type::Aggregate(aggregate) => {
                            let mut struct_table = collect_struct_table_from_heads(heads.iter());
                            for module in imported_module_registry_query(self, source).values() {
                                for info in module.structs.iter() {
                                    struct_table.insert(info.clone());
                                }
                            }
                            let Some(info) = struct_table.get_aggregate(aggregate) else {
                                return Vec::new();
                            };
                            let mut fields = info.fields.values().collect::<Vec<_>>();
                            fields.sort_by(|left, right| left.name.cmp(&right.name));
                            return fields
                                .into_iter()
                                .filter(|field| field.name.starts_with(&context.prefix))
                                .map(|field| CompletionItem {
                                    label: field.name.clone(),
                                    detail: Some(display_type(&field.ty)),
                                })
                                .collect();
                        }
                        _ => {}
                    }
                }
            }
            return Vec::new();
        }
        let Some(prefix) = local_prefix else {
            return Vec::new();
        };
        for head in heads.iter() {
            if let DeclHead::Proc(proc_head) = head
                && proc_head.definition_span.start <= byte_offset
            {
                let typed = full_typed_module_query(self, source);
                let Some(proc) = typed.module.decls.iter().find_map(|decl| match decl {
                    Decl::Proc(proc) if proc.decl_id == proc_head.decl_id => Some(proc),
                    _ => None,
                }) else {
                    continue;
                };
                let mut items = Vec::new();
                for param in &proc.params {
                    if param.binding.name.starts_with(&prefix) {
                        items.push(CompletionItem {
                            label: param.binding.name.clone(),
                            detail: Some(display_type(&param.binding.ty)),
                        });
                    }
                }
                collect_local_completions_from_block(&proc.body, byte_offset, &prefix, &mut items);
                items.sort_by(|left, right| left.label.cmp(&right.label));
                items.dedup_by(|left, right| left.label == right.label);
                if !items.is_empty() {
                    return items;
                }
            }
        }
        Vec::new()
    }

    pub fn hover_at(&self, source_id: SourceId, byte_offset: usize) -> Option<HoverInfo> {
        let source = self.lookup_source(source_id);
        let typed = typed_module_query(self, source);
        for decl in &typed.module.decls {
            match decl {
                Decl::Struct(item)
                    if item.definition_span.start <= byte_offset
                        && byte_offset < item.definition_span.end =>
                {
                    return Some(HoverInfo {
                        ty: "type".to_string(),
                        value: None,
                        note: item.note.as_ref().map(|note| note.join("\n")),
                        definition: Some(self.definition_location(
                            item.canonical_path.module.clone(),
                            item.definition_span,
                        )),
                    });
                }
                Decl::Proc(item)
                    if item.definition_span.start <= byte_offset
                        && byte_offset < item.definition_span.end =>
                {
                    return Some(HoverInfo {
                        ty: "proc".to_string(),
                        value: None,
                        note: item.note.as_ref().map(|note| note.join("\n")),
                        definition: Some(self.definition_location(
                            item.canonical_path.module.clone(),
                            item.definition_span,
                        )),
                    });
                }
                _ => {}
            }
        }
        if let Some(reference) = type_references_query(self, source)
            .iter()
            .find(|reference| {
                reference.span.start <= byte_offset && byte_offset < reference.span.end
            })
        {
            let definition = self.definition_location(
                ModuleKey::SourcePath(source.path(self)),
                reference.definition_span,
            );
            let note = self.find_definition_note_at_location(&definition);
            return Some(HoverInfo {
                ty: "type".to_string(),
                value: None,
                note,
                definition: Some(definition),
            });
        }
        let heads = decl_heads_query(self, source);
        for (index, head) in heads.iter().enumerate() {
            if matches!(head, DeclHead::Proc(_)) {
                let expr_facts = proc_expr_facts_query(self, source, index as u32);
                if let Some(fact) = expr_facts
                    .iter()
                    .rev()
                    .find(|fact| fact.span.start <= byte_offset && byte_offset < fact.span.end)
                {
                    let definition = fact.resolved_to.as_ref().map(|resolved| {
                        self.definition_location(
                            resolved.definition_module.clone(),
                            resolved.definition_span,
                        )
                    });
                    let note = definition
                        .as_ref()
                        .and_then(|definition| self.find_definition_note_at_location(definition));
                    return Some(HoverInfo {
                        ty: display_type(&fact.ty),
                        value: fact.const_value.as_ref().map(display_value),
                        note,
                        definition,
                    });
                }
            }
        }
        None
    }

    fn lookup_source(&self, source_id: SourceId) -> SourceProgram {
        self.sources
            .get(&source_id)
            .copied()
            .unwrap_or_else(|| panic!("unknown source id {:?}", source_id))
    }

    fn definition_location(&self, module_key: ModuleKey, span: Span) -> DefinitionLocation {
        if let Some(origin) = self.generated_origin_location(&module_key, span) {
            return origin;
        }
        let source_path = match &module_key {
            ModuleKey::SourcePath(path) => Some(path.clone()),
            ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => None,
        };
        DefinitionLocation {
            module_key,
            source_path,
            span,
        }
    }

    fn generated_origin_location(
        &self,
        module_key: &ModuleKey,
        span: Span,
    ) -> Option<DefinitionLocation> {
        let ModuleKey::SourcePath(path) = module_key else {
            return None;
        };
        let source_id = self.source_id_for_path(path)?;
        let source = self.lookup_source(source_id);
        let elaborated = elaborated_module_query(self, source);
        let provenance = elaborated
            .module
            .generated_decls
            .iter()
            .find(|decl| {
                (match &decl.head {
                    DeclHead::Struct(item) => item.definition_span,
                    DeclHead::Protocol(item) => item.definition_span,
                    DeclHead::Const(item) => item.definition_span,
                    DeclHead::Proc(item) => item.definition_span,
                }) == span
            })
            .map(|decl| &decl.provenance)?;
        let source_path = match &provenance.origin_module_key {
            ModuleKey::SourcePath(path) => Some(path.clone()),
            ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => None,
        };
        Some(DefinitionLocation {
            module_key: provenance.origin_module_key.clone(),
            source_path,
            span: provenance.origin_span,
        })
    }

    fn find_definition_note_at_location(&self, definition: &DefinitionLocation) -> Option<String> {
        let ModuleKey::SourcePath(path) = &definition.module_key else {
            return None;
        };
        let source_id = self.source_id_for_path(path)?;
        let typed = full_typed_module_query(self, self.lookup_source(source_id));
        find_definition_note(&typed.module, definition.span)
    }
}

fn collect_local_completions_from_block(
    block: &ysa_sema::Block,
    byte_offset: usize,
    prefix: &str,
    items: &mut Vec<CompletionItem>,
) {
    for statement in &block.statements {
        match statement {
            Stmt::Bind { binding, .. } if binding.definition_span.start < byte_offset => {
                if binding.name.starts_with(prefix) {
                    items.push(CompletionItem {
                        label: binding.name.clone(),
                        detail: Some(display_type(&binding.ty)),
                    });
                }
            }
            Stmt::For(statement) if statement.span.start < byte_offset => {
                for binding in &statement.bindings {
                    if binding.definition_span.start < byte_offset
                        && binding.name.starts_with(prefix)
                    {
                        items.push(CompletionItem {
                            label: binding.name.clone(),
                            detail: Some(display_type(&binding.ty)),
                        });
                    }
                }
                collect_local_completions_from_block(&statement.body, byte_offset, prefix, items);
            }
            Stmt::While(statement) if statement.span.start < byte_offset => {
                collect_local_completions_from_block(&statement.body, byte_offset, prefix, items);
            }
            Stmt::Match { arms, span, .. } if span.start < byte_offset => {
                for arm in arms {
                    collect_match_pattern_completion(&arm.pattern, byte_offset, prefix, items);
                    collect_local_completions_from_block(&arm.block, byte_offset, prefix, items);
                }
            }
            Stmt::Defer(block) => {
                collect_local_completions_from_block(block, byte_offset, prefix, items);
            }
            Stmt::Bind { .. }
            | Stmt::For(_)
            | Stmt::While(_)
            | Stmt::Match { .. }
            | Stmt::Assign { .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. }
            | Stmt::Give { .. }
            | Stmt::Return { .. }
            | Stmt::Expr(_) => {}
        }
    }
}

fn collect_match_pattern_completion(
    pattern: &ysa_sema::MatchPattern,
    byte_offset: usize,
    prefix: &str,
    items: &mut Vec<CompletionItem>,
) {
    let binding = match pattern {
        ysa_sema::MatchPattern::TagVariant { binding, .. }
        | ysa_sema::MatchPattern::OptionSome { binding, .. } => binding.as_ref(),
        ysa_sema::MatchPattern::Wildcard(_)
        | ysa_sema::MatchPattern::Int(_, _)
        | ysa_sema::MatchPattern::Bool(_, _)
        | ysa_sema::MatchPattern::String(_, _)
        | ysa_sema::MatchPattern::OptionNone(_) => None,
    };
    if let Some(binding) = binding
        && binding.definition_span.start < byte_offset
        && binding.name.starts_with(prefix)
    {
        items.push(CompletionItem {
            label: binding.name.clone(),
            detail: Some(display_type(&binding.ty)),
        });
    }
}

fn expected_type_for_inferred_member(
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    for decl in &module.decls {
        let Decl::Proc(proc) = decl else {
            continue;
        };
        if let Some(ty) = expected_type_for_inferred_member_in_block(
            &proc.body,
            &proc.return_type,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ) {
            return Some(ty);
        }
    }
    None
}

fn expected_type_for_inferred_member_in_block<'a>(
    block: &'a ysa_sema::Block,
    return_type: &'a Type,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    for statement in &block.statements {
        match statement {
            Stmt::Bind { binding, value, .. } => {
                if let Some(ty) = expected_type_for_inferred_member_in_expr(
                    value,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                ) {
                    return Some(ty);
                }
                if value.span.start <= byte_offset
                    && byte_offset <= value.span.end
                    && !matches!(binding.ty, Type::Unknown)
                {
                    return Some(binding.ty.clone());
                }
            }
            Stmt::Assign { target, value, .. } => {
                if let Some(ty) = expected_type_for_inferred_member_in_expr(
                    value,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                ) {
                    return Some(ty);
                }
                if value.span.start <= byte_offset
                    && byte_offset <= value.span.end
                    && !matches!(target.ty, Type::Unknown)
                {
                    return Some(target.ty.clone());
                }
            }
            Stmt::Return {
                value: Some(value), ..
            } => {
                if let Some(ty) = expected_type_for_inferred_member_in_expr(
                    value,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                ) {
                    return Some(ty);
                }
                if value.span.start <= byte_offset
                    && byte_offset <= value.span.end
                    && !matches!(return_type, Type::Unknown)
                {
                    return Some(return_type.clone());
                }
            }
            Stmt::For(statement) => {
                if let Some(ty) = expected_type_for_inferred_member_in_block(
                    &statement.body,
                    return_type,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                ) {
                    return Some(ty);
                }
            }
            Stmt::While(statement) => {
                if let Some(ty) = expected_type_for_inferred_member_in_block(
                    &statement.body,
                    return_type,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                ) {
                    return Some(ty);
                }
            }
            Stmt::Match { value, arms, .. } => {
                for arm in arms {
                    if pattern_contains_offset(&arm.pattern, byte_offset)
                        && !matches!(value.ty, Type::Unknown)
                    {
                        return Some(value.ty.clone());
                    }
                    if let Some(ty) = expected_type_for_inferred_member_in_block(
                        &arm.block,
                        return_type,
                        module,
                        module_registry,
                        struct_table,
                        byte_offset,
                    ) {
                        return Some(ty);
                    }
                }
            }
            Stmt::Defer(block) => {
                if let Some(ty) = expected_type_for_inferred_member_in_block(
                    block,
                    return_type,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                ) {
                    return Some(ty);
                }
            }
            Stmt::Give { value, .. } | Stmt::Expr(value) => {
                return expected_type_for_inferred_member_in_expr(
                    value,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                );
            }
            Stmt::Return { value: None, .. } | Stmt::Break { .. } | Stmt::Continue { .. } => {}
        }
    }
    None
}

fn pattern_contains_offset(pattern: &ysa_sema::MatchPattern, byte_offset: usize) -> bool {
    match pattern {
        ysa_sema::MatchPattern::TagVariant { span, .. }
        | ysa_sema::MatchPattern::OptionSome { span, .. }
        | ysa_sema::MatchPattern::Wildcard(span)
        | ysa_sema::MatchPattern::Int(_, span)
        | ysa_sema::MatchPattern::Bool(_, span)
        | ysa_sema::MatchPattern::String(_, span)
        | ysa_sema::MatchPattern::OptionNone(span) => {
            span.start <= byte_offset && byte_offset <= span.end
        }
    }
}

fn expected_type_for_inferred_member_in_expr(
    expr: &Expr,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    match &expr.kind {
        ysa_sema::ExprKind::StructValueLiteral(fields) => {
            let aggregate = match &expr.ty {
                Type::Aggregate(aggregate) => Some(aggregate),
                _ => None,
            };
            for field in fields {
                if field.value.span.start <= byte_offset && byte_offset <= field.value.span.end {
                    if let Some(aggregate) = aggregate
                        && let Some(info) = struct_table.get_aggregate(aggregate)
                        && let Some(expected_field) = info.fields.get(&field.name)
                    {
                        return Some(expected_field.ty.clone());
                    }
                    return expected_type_for_inferred_member_in_expr(
                        &field.value,
                        module,
                        module_registry,
                        struct_table,
                        byte_offset,
                    );
                }
            }
            None
        }
        ysa_sema::ExprKind::Call(callee, args) => {
            for (index, arg) in args.iter().enumerate() {
                if arg.span.start <= byte_offset && byte_offset <= arg.span.end {
                    if let Some(param_ty) =
                        call_param_type(module, module_registry, expr, callee, index)
                    {
                        return Some(param_ty);
                    }
                    return expected_type_for_inferred_member_in_expr(
                        arg,
                        module,
                        module_registry,
                        struct_table,
                        byte_offset,
                    );
                }
            }
            expected_type_for_inferred_member_in_expr(
                callee,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }
        ysa_sema::ExprKind::TagValueLiteral {
            value: Some(value), ..
        }
        | ysa_sema::ExprKind::ErrorUnionOk(value)
        | ysa_sema::ExprKind::ErrorUnionErr(value)
        | ysa_sema::ExprKind::OptionSome(value)
        | ysa_sema::ExprKind::AddressOf(value)
        | ysa_sema::ExprKind::Not(value)
        | ysa_sema::ExprKind::Deref(value)
        | ysa_sema::ExprKind::Try(value)
        | ysa_sema::ExprKind::Field(value, _) => expected_type_for_inferred_member_in_expr(
            value,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ),
        ysa_sema::ExprKind::SliceIndex(base, index) => expected_type_for_inferred_member_in_expr(
            base,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
        .or_else(|| {
            expected_type_for_inferred_member_in_expr(
                index,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::SliceRange { base, start, end } => {
            expected_type_for_inferred_member_in_expr(
                base,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
            .or_else(|| {
                expected_type_for_inferred_member_in_expr(
                    start,
                    module,
                    module_registry,
                    struct_table,
                    byte_offset,
                )
            })
            .or_else(|| {
                end.as_deref().and_then(|end| {
                    expected_type_for_inferred_member_in_expr(
                        end,
                        module,
                        module_registry,
                        struct_table,
                        byte_offset,
                    )
                })
            })
        }
        ysa_sema::ExprKind::Binary(left, _, right)
        | ysa_sema::ExprKind::Compare(left, _, right)
        | ysa_sema::ExprKind::OrElse(left, right) => expected_type_for_inferred_member_in_expr(
            left,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
        .or_else(|| {
            expected_type_for_inferred_member_in_expr(
                right,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::Catch { expr, block, .. } => expected_type_for_inferred_member_in_expr(
            expr,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
        .or_else(|| {
            expected_type_for_inferred_member_in_block(
                block,
                &Type::Unknown,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::ArrayValueLiteral(values) => values.iter().find_map(|value| {
            expected_type_for_inferred_member_in_expr(
                value,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::Int(_)
        | ysa_sema::ExprKind::Float(_)
        | ysa_sema::ExprKind::Bool(_)
        | ysa_sema::ExprKind::String(_)
        | ysa_sema::ExprKind::StructTypeLiteral(_)
        | ysa_sema::ExprKind::TagValueLiteral { value: None, .. }
        | ysa_sema::ExprKind::OptionNone
        | ysa_sema::ExprKind::Name(_)
        | ysa_sema::ExprKind::InferredMember(_)
        | ysa_sema::ExprKind::Builtin(_) => None,
    }
}

fn call_param_type(
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    call: &Expr,
    callee: &Expr,
    index: usize,
) -> Option<Type> {
    if let Type::Proc { params, .. } = &callee.ty {
        return params.get(index).map(|param| param.ty.clone());
    }
    let resolved = call.resolved_to.as_ref().or(callee.resolved_to.as_ref())?;
    if let Some(path) = &resolved.canonical_path {
        if let Some(ty) = module_registry
            .values()
            .find_map(|module| module.proc_heads.get(path))
            .and_then(|proc| proc.params.get(index))
            .map(|param| param.binding.ty.clone())
        {
            return Some(ty);
        }
        return module
            .decls
            .iter()
            .find_map(|decl| match decl {
                Decl::Proc(proc) if &proc.canonical_path == path => proc.params.get(index),
                _ => None,
            })
            .map(|param| param.binding.ty.clone());
    }
    module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.definition_span == resolved.definition_span => {
                proc.params.get(index)
            }
            _ => None,
        })
        .map(|param| param.binding.ty.clone())
}

fn completion_struct_table(heads: &[DeclHead], module_registry: &ModuleRegistry) -> StructTable {
    let mut struct_table = collect_struct_table_from_heads(heads.iter());
    for module in module_registry.values() {
        for info in module.structs.iter() {
            struct_table.insert(info.clone());
        }
    }
    struct_table
}

fn tag_variant_completions(
    struct_table: &StructTable,
    expected_ty: &Type,
    prefix: &str,
) -> Vec<CompletionItem> {
    let Type::Aggregate(aggregate) = expected_ty else {
        return Vec::new();
    };
    let Some(info) = struct_table.get_aggregate(aggregate) else {
        return Vec::new();
    };
    if info.kind != ysa_sema::AggregateKind::Tag {
        return Vec::new();
    }
    let mut variants = info.fields.values().collect::<Vec<_>>();
    variants.sort_by(|left, right| left.name.cmp(&right.name));
    variants
        .into_iter()
        .filter(|field| field.name.starts_with(prefix))
        .map(|field| CompletionItem {
            label: format!(".{}", field.name),
            detail: Some(display_type(&field.ty)),
        })
        .collect()
}

struct MemberCompletionContext {
    base_start: usize,
    base_end: usize,
    prefix: String,
}

fn identifier_prefix_at(text: &str, byte_offset: usize) -> Option<String> {
    let offset = byte_offset.min(text.len());
    let mut start = offset;
    while start > 0 {
        let ch = text[..start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        start -= ch.len_utf8();
    }
    (start < offset).then(|| text[start..offset].to_string())
}

fn builtin_prefix_at(text: &str, byte_offset: usize) -> Option<String> {
    let offset = byte_offset.min(text.len());
    let mut start = offset;
    while start > 0 {
        let ch = text[..start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        start -= ch.len_utf8();
    }
    if start == 0 || text[..start].chars().next_back()? != '@' {
        return None;
    }
    Some(text[start..offset].to_string())
}

fn builtin_completions(prefix: &str) -> Vec<CompletionItem> {
    [
        "This",
        "createAlloc",
        "createGC",
        "extern",
        "import",
        "intCast",
        "jsModule",
        "linkSet",
        "memCopy",
        "memCopyN",
        "memSet",
        "ptrCast",
        "systemLibrary",
        "target",
        "truncate",
        "withGC",
    ]
    .into_iter()
    .filter(|name| name.starts_with(prefix))
    .map(|name| CompletionItem {
        label: format!("@{name}"),
        detail: Some("builtin".to_string()),
    })
    .collect()
}

fn inferred_member_prefix_at(text: &str, byte_offset: usize) -> Option<String> {
    let offset = byte_offset.min(text.len());
    let mut prefix_start = offset;
    while prefix_start > 0 {
        let ch = text[..prefix_start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        prefix_start -= ch.len_utf8();
    }
    if prefix_start == 0 || text[..prefix_start].chars().next_back()? != '.' {
        return None;
    }
    let dot = prefix_start - '.'.len_utf8();
    if dot > 0 {
        let before_dot = text[..dot].chars().next_back()?;
        if is_identifier_char(before_dot) {
            return None;
        }
    }
    Some(text[prefix_start..offset].to_string())
}

fn member_completion_context(text: &str, byte_offset: usize) -> Option<MemberCompletionContext> {
    let offset = byte_offset.min(text.len());
    let mut prefix_start = offset;
    while prefix_start > 0 {
        let ch = text[..prefix_start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        prefix_start -= ch.len_utf8();
    }
    if prefix_start == 0 || text[..prefix_start].chars().next_back()? != '.' {
        return None;
    }
    let dot = prefix_start - '.'.len_utf8();
    let mut base_start = dot;
    while base_start > 0 {
        let ch = text[..base_start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        base_start -= ch.len_utf8();
    }
    if base_start == dot {
        return None;
    }
    Some(MemberCompletionContext {
        base_start,
        base_end: dot,
        prefix: text[prefix_start..offset].to_string(),
    })
}

fn is_identifier_char(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

fn find_definition_note(module: &SemanticModule, definition: Span) -> Option<String> {
    for decl in &module.decls {
        match decl {
            Decl::Struct(item) if item.definition_span == definition => {
                return item.note.as_ref().map(|note| note.join("\n"));
            }
            Decl::Const(item) => {
                if item.definition_span == definition {
                    return item.note.as_ref().map(|note| note.join("\n"));
                }
            }
            Decl::Protocol(item) => {
                if item.definition_span == definition {
                    return item.note.as_ref().map(|note| note.join("\n"));
                }
                for method in &item.methods {
                    if method.definition_span == definition {
                        return method.note.as_ref().map(|note| note.join("\n"));
                    }
                }
            }
            Decl::Proc(item) => {
                if item.definition_span == definition {
                    return item.note.as_ref().map(|note| note.join("\n"));
                }
                for param in &item.params {
                    if param.binding.definition_span == definition {
                        return param.binding.note.as_ref().map(|note| note.join("\n"));
                    }
                }
                if let Some(note) = find_binding_note_in_block(&item.body, definition) {
                    return Some(note);
                }
            }
            Decl::Struct(_) => {}
        }
    }
    None
}

fn find_binding_note_in_block(block: &ysa_sema::Block, definition: Span) -> Option<String> {
    for stmt in &block.statements {
        if let ysa_sema::Stmt::Bind { binding, .. } = stmt
            && binding.definition_span == definition
        {
            return binding.note.as_ref().map(|note| note.join("\n"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ysa_diagnostics::{Severity, Span};
    use ysa_sema::{CanonicalPath, Decl, ModuleKey, Type, Value, standard_library_source_path};

    use super::{
        Database, DefinitionLocation, HoverInfo, LspWorkspace, reachable_typed_modules_query,
    };

    #[test]
    fn exposes_parse_sema_and_mir_queries() {
        let source = r#"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
                value :: 1
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        assert!(
            db.diagnostics(source_id).is_empty(),
            "{:?}",
            db.diagnostics(source_id)
        );
        assert_eq!(db.parse(source_id).value.items.len(), 2);
        assert_eq!(db.declared_module(source_id).value.source_heads.len(), 2);
        assert!(
            db.registration_requests(source_id)
                .value
                .requests
                .is_empty()
        );
        assert!(
            db.elaborated_module(source_id)
                .value
                .module
                .generated_decls
                .is_empty()
        );
        assert_eq!(db.typed_module(source_id).value.module.decls.len(), 2);
        assert_eq!(db.typed_module(source_id).value.module.decls.len(), 2);
        assert_eq!(db.typed_module(source_id).value.module.containers.len(), 2);
        assert_eq!(db.mir(source_id).value.functions.len(), 1);
        let facts = db.proc_expr_facts(source_id, 1);
        assert!(!facts.is_empty());
        assert_eq!(db.comptime_value(source_id, 1, 0), Some(Value::Int(1)));
        assert_eq!(db.comptime_value(source_id, 1, 1), Some(Value::Int(1)));
    }

    #[test]
    fn updates_invalidate_salsa_queries() {
        let good = r#"
            main :: proc () i64 {
                value :: 1
                return value
            }
        "#;
        let bad = r#"
            main :: proc () i64 {
                value :: true
                return value
            }
        "#;

        let (mut db, source_id) = Database::from_source("<test>", good);
        assert!(db.diagnostics(source_id).is_empty());

        db.update_source(source_id, bad);
        let diagnostics = db.mir(source_id).diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.message.contains("Return type mismatch.")),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn lsp_workspace_updates_open_document_diagnostics() {
        let good = r#"
            main :: proc () i64 {
                value :: 1
                return value
            }
        "#;
        let bad = r#"
            main :: proc () i64 {
                value :: true
                return value
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        let source_id = workspace.open_document(path, bad);
        let diagnostics = workspace.mir_diagnostics(path).unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.message.contains("Return type mismatch.")),
            "{diagnostics:?}"
        );

        let changed_source_id = workspace.change_document(path, good);
        assert_eq!(changed_source_id, source_id);
        let diagnostics = workspace.mir_diagnostics(path).unwrap();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn lsp_workspace_preserves_source_locations_for_diagnostics() {
        let source = r#"
            main :: proc () i64 {
                value :: true
                return value
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let diagnostics = workspace.located_mir_diagnostics(path).unwrap();
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
            .unwrap();
        let range = diagnostic.range.as_ref().unwrap();

        assert_eq!(diagnostic.severity, Severity::Error);
        assert_eq!(range.start.line, 4);
        assert_eq!(range.start.column, 24);
        assert_eq!(
            diagnostic.span,
            Some(Span::new(
                source.rfind("value").unwrap(),
                source.rfind("value").unwrap() + "value".len()
            ))
        );
    }

    #[test]
    fn lsp_workspace_queries_hover_and_definition_from_open_document() {
        let source = r#"
            ; proc note
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let value_use = source.rfind("value").unwrap();
        let value_def = source.find("value ::").unwrap();

        assert_eq!(
            workspace.hover_at(path, value_use),
            Some(HoverInfo {
                ty: "i64".to_string(),
                value: None,
                note: Some("value note".to_string()),
                definition: Some(DefinitionLocation {
                    module_key: ModuleKey::SourcePath(path.to_string()),
                    source_path: Some(path.to_string()),
                    span: Span::new(value_def, value_def + "value".len()),
                }),
            })
        );
        assert_eq!(
            workspace.definition_at(path, value_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath(path.to_string()),
                source_path: Some(path.to_string()),
                span: Span::new(value_def, value_def + "value".len()),
            })
        );
    }

    #[test]
    fn lsp_workspace_hovers_specialized_generic_call_result() {
        let source = r#"
            first :: proc(T: type, items: []T) T {
                return items[0]
            }

            main :: proc(values: []i32) i32 {
                picked :: first(i32, values)
                return picked
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let call_use = source.find("first(i32, values)").unwrap();

        assert_eq!(workspace.hover_at(path, call_use).unwrap().ty, "i32");
        assert_eq!(
            workspace.definition_at(path, call_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath(path.to_string()),
                source_path: Some(path.to_string()),
                span: Span::new(
                    source.find("first :: proc").unwrap(),
                    source.find("first :: proc").unwrap() + "first".len()
                ),
            })
        );
    }

    #[test]
    fn lsp_workspace_hover_includes_compile_time_known_value() {
        let source = r#"
            main :: proc() i32 {
                value :: 42
                return value
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let value_use = source.rfind("value").unwrap();
        let hover = workspace.hover_at(path, value_use).unwrap();

        assert_eq!(hover.ty, "i32");
        assert_eq!(hover.value, Some("42".to_string()));
    }

    #[test]
    fn lsp_workspace_finds_definition_through_imports() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
        let math = r#"
            answer :: proc() i32 {
                return 42
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", main);
        workspace.open_document("src/math.ysa", math);
        let member_use = main.find("answer()").unwrap();
        let answer_def = math.find("answer ::").unwrap();

        assert_eq!(
            workspace.definition_at("src/main.ysa", member_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("src/math.ysa".to_string()),
                source_path: Some("src/math.ysa".to_string()),
                span: Span::new(answer_def, answer_def + "answer".len()),
            })
        );
    }

    #[test]
    fn lsp_workspace_invalidates_open_documents_when_import_appears_later() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
        let math = r#"
            answer :: proc() i32 {
                return 42
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", main);
        let diagnostics = workspace.mir_diagnostics("src/main.ysa").unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("has no member `answer`")),
            "{diagnostics:?}"
        );

        workspace.open_document("src/math.ysa", math);
        let diagnostics = workspace.mir_diagnostics("src/main.ysa").unwrap();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn lsp_workspace_handles_incomplete_proc_without_panicking() {
        let source = r#"
            main :: proc() i32 {
                value ::
                return value
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);

        let diagnostics = workspace.located_diagnostics("src/main.ysa").unwrap();
        assert!(!diagnostics.is_empty(), "{diagnostics:?}");

        let offset = source.rfind("value").unwrap() + "value".len();
        let _ = workspace.hover_at("src/main.ysa", offset);
        let completions = workspace.completions_at("src/main.ysa", offset);
        assert!(completions.iter().all(|item| !item.label.is_empty()));
    }

    #[test]
    fn lsp_workspace_handles_incomplete_nested_const_without_panicking() {
        let source = r#"
            Box :: struct {
                value ::
            }

            main :: proc() i32 {
                return 0
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);

        let diagnostics = workspace.located_diagnostics("src/main.ysa").unwrap();
        assert!(!diagnostics.is_empty(), "{diagnostics:?}");
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.range.is_some())
        );

        let offset = source.find("value").unwrap() + "value".len();
        let _ = workspace.hover_at("src/main.ysa", offset);
        let completions = workspace.completions_at("src/main.ysa", offset);
        assert!(completions.iter().all(|item| !item.label.is_empty()));
    }

    #[test]
    fn lsp_workspace_handles_incomplete_comptime_type_call_without_panicking() {
        let source = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    value : T,
                }
            }

            main :: proc(value: Pair() i32 {
                return value.value
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);

        let diagnostics = workspace.located_diagnostics("src/main.ysa").unwrap();
        assert!(!diagnostics.is_empty(), "{diagnostics:?}");
        let offset = source.find("value.value").unwrap() + "value.".len();
        let _ = workspace.hover_at("src/main.ysa", offset);
        let _ = workspace.completions_at("src/main.ysa", offset);
    }

    #[test]
    fn lsp_workspace_keeps_local_completion_with_unresolved_names() {
        let source = r#"
            main :: proc(input: i32) i32 {
                value :: missing_name
                return in
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);

        let offset = source.rfind("in").unwrap() + "in".len();
        let completions = workspace.completions_at("src/main.ysa", offset);
        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["input"]
        );
    }

    #[test]
    fn lsp_workspace_completes_imported_module_members() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
        let math = r#"
            answer :: proc() i32 {
                return 42
            }

            amount :: 3
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", main);
        workspace.open_document("src/math.ysa", math);
        let offset = main.rfind("math.").unwrap() + "math.".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["amount", "answer"]
        );
    }

    #[test]
    fn lsp_workspace_filters_imported_module_member_completions_by_prefix() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
        let math = r#"
            answer :: proc() i32 {
                return 42
            }

            amount :: 3
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", main);
        workspace.open_document("src/math.ysa", math);
        let offset = main.rfind("math.an").unwrap() + "math.an".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["answer"]
        );
    }

    #[test]
    fn lsp_workspace_completes_struct_fields() {
        let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc(pair: Pair) i32 {
                return pair.left
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind("pair.").unwrap() + "pair.".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["left", "right"]
        );
    }

    #[test]
    fn lsp_workspace_completes_tag_variants() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                return Answer.yes{42}
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind("Answer.").unwrap() + "Answer.".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["no", "yes"]
        );
    }

    #[test]
    fn lsp_workspace_completes_inferred_tag_variants_for_binding_type() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                value : Answer = .ye
                return value
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind(".ye").unwrap() + ".ye".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![".yes"]
        );
    }

    #[test]
    fn lsp_workspace_completes_inferred_tag_variants_for_return_type() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                return .n
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind(".n").unwrap() + ".n".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![".no"]
        );
    }

    #[test]
    fn lsp_workspace_completes_inferred_tag_variants_for_assignment_value() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                value : Answer = Answer.no
                value = .ye
                return value
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind(".ye").unwrap() + ".ye".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![".yes"]
        );
    }

    #[test]
    fn lsp_workspace_completes_inferred_tag_variants_for_call_argument() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            take :: proc(answer: Answer) Answer {
                return answer
            }

            main :: proc() Answer {
                return take(.ye)
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind(".ye").unwrap() + ".ye".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![".yes"]
        );
    }

    #[test]
    fn lsp_workspace_completes_inferred_tag_variants_for_struct_field_value() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            Box :: struct {
                answer : Answer,
            }

            main :: proc() Box {
                return Box.{ answer: .ye }
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind(".ye").unwrap() + ".ye".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![".yes"]
        );
    }

    #[test]
    fn lsp_workspace_completes_inferred_tag_variants_for_match_pattern() {
        let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc(value: Answer) i32 {
                match value {
                    .ye => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind(".ye").unwrap() + ".ye".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![".yes"]
        );
    }

    #[test]
    fn lsp_workspace_completes_local_bindings_and_params() {
        let source = r#"
            main :: proc(input: i32) i32 {
                inner :: 2
                return in
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.rfind("in").unwrap() + "in".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["inner", "input"]
        );
    }

    #[test]
    fn lsp_workspace_completes_builtin_names() {
        let source = r#"
            main :: proc() i32 {
                target :: @tar
                return 0
            }
        "#;

        let mut workspace = LspWorkspace::new();
        workspace.open_document("src/main.ysa", source);
        let offset = source.find("@tar").unwrap() + "@tar".len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["@target"]
        );
    }

    #[test]
    fn lsp_workspace_hovers_generated_type_members() {
        let source = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            make_pair :: proc() Pair(i32) {
                return Pair(i32).{
                    left: 20,
                    right: 22,
                }
            }

            main :: proc() i32 {
                pair : Pair(i32) = make_pair()
                return pair.left
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let member_use = source.find("pair.left").unwrap() + "pair.".len();

        assert_eq!(workspace.hover_at(path, member_use).unwrap().ty, "i32");
    }

    #[test]
    fn lsp_workspace_definition_for_generated_type_points_to_type_call() {
        let source = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            main :: proc(pair: Pair(i32)) i32 {
                return pair.left
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let type_use = source.find("Pair(i32)").unwrap();

        assert_eq!(
            workspace.definition_at(path, type_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath(path.to_string()),
                source_path: Some(path.to_string()),
                span: Span::new(type_use, type_use + "Pair(i32)".len()),
            })
        );
    }

    #[test]
    fn lsp_workspace_definition_for_generated_member_points_to_type_call() {
        let source = r#"
            Box :: comptime proc(T: type) type {
                return struct {
                    value : T,

                    get :: proc(self: Box(T)) T {
                        return self.value
                    }
                }
            }

            main :: proc(box: Box(i32)) i32 {
                return box.get()
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        workspace.open_document(path, source);
        let type_call = source.rfind("Box(i32)").unwrap();
        let member_use = source.rfind("get").unwrap();

        assert_eq!(
            workspace.definition_at(path, member_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath(path.to_string()),
                source_path: Some(path.to_string()),
                span: Span::new(type_call, type_call + "Box(i32)".len()),
            })
        );
    }

    #[test]
    fn lsp_workspace_close_removes_only_editor_state() {
        let source = r#"
            main :: proc () i64 {
                return 1
            }
        "#;
        let path = "src/main.ysa";

        let mut workspace = LspWorkspace::new();
        let source_id = workspace.open_document(path, source);

        assert_eq!(workspace.close_document(path), Some(source_id));
        assert_eq!(workspace.source_id_for_path(path), Some(source_id));
        assert!(workspace.diagnostics(path).unwrap().is_empty());
    }

    #[test]
    fn invalid_address_of_reports_a_diagnostic_without_crashing_mir_queries() {
        let source = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                ptr :: ^add_one(1)
                return 0
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let diagnostics = db.mir(source_id).diagnostics;
        assert!(
            diagnostics.iter().any(|diag| diag
                .message
                .contains("cannot take the address of a non-place expression")),
            "{diagnostics:?}"
        );
        let _ = db.mir(source_id);
    }

    #[test]
    fn header_diagnostics_do_not_analyze_proc_bodies() {
        let source = r#"
            main :: proc() i32 {
                return true
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let diagnostics = db.diagnostics(source_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let diagnostics = db.mir(source_id).diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.message.contains("Return type mismatch.")),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn mir_only_lowers_and_checks_reachable_proc_bodies() {
        let source = r#"
            main :: proc() i32 {
                return 1
            }

            unused :: proc() i32 {
                return true
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let result = db.mir(source_id);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(result.value.functions.len(), 1);
        assert_eq!(result.value.functions[0].name, "main");
    }

    #[test]
    fn mir_reports_reachable_imported_body_diagnostics() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.bad()
            }
        "#;
        let math = r#"
            bad :: proc() i32 {
                return true
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.mir(main_id).diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.message.contains("Return type mismatch.")),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn mir_analyzes_imported_bodies_with_resolved_header_types() {
        let main = r#"
            io :: @import("./io.ysa")
            file :: @import("./file.ysa")

            main :: proc() u8 {
                io_value : io.Io = io.Io.{
                    canceled: false,
                }
                item : file.File = file.File.{}
                return item.run(io_value)
            }
        "#;
        let io = r#"
            Io :: struct {
                canceled : bool,

                cancel_requested :: proc(self: Io) bool {
                    return self.canceled
                }
            }
        "#;
        let file = r#"
            io :: @import("./io.ysa")

            File :: struct {
                run :: proc(self: File, io_value: io.Io) u8 {
                    match io_value.cancel_requested() {
                        true => {
                            return 1
                        }
                        false => {
                            return 2
                        }
                    }
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/io.ysa", io);
        db.insert_source("src/file.ysa", file);

        let diagnostics = db.mir_diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn mir_lowers_reachable_imported_proc_bodies() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.add_one(41)
            }
        "#;
        let math = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let result = db.mir(main_id);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let names = result
            .value
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["main", "add_one"]);
    }

    #[test]
    fn invalid_nullable_dereference_reports_a_diagnostic_without_crashing_mir_queries() {
        let source = r#"
            Node :: struct {
                value : i32,
                next : ?^Node,
            }

            main :: proc() i32 {
                node : Node = Node.{
                    value: 10,
                    next: None,
                }
                return node.next^.value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let diagnostics = db.mir(source_id).diagnostics;
        assert!(
            diagnostics.iter().any(|diag| diag
                .message
                .contains("cannot dereference nullable pointer; handle `?T` with `match` first")),
            "{diagnostics:?}"
        );
        let _ = db.mir(source_id);
    }

    #[test]
    fn invalid_place_diagnostics_have_source_locations() {
        let source = r#"
            main :: proc() i32 {
                missing = 1
                value : i32 = 1
                value^ = 2
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let diagnostics = db.located_mir_diagnostics(source_id);
        let missing = diagnostics
            .iter()
            .find(|diag| diag.message.contains("unknown binding `missing`"))
            .unwrap_or_else(|| panic!("expected missing binding diagnostic: {diagnostics:?}"));
        let deref = diagnostics
            .iter()
            .find(|diag| {
                diag.message
                    .contains("cannot dereference non-pointer type `i32`")
            })
            .unwrap_or_else(|| panic!("expected invalid dereference diagnostic: {diagnostics:?}"));

        assert!(missing.range.is_some(), "{missing:?}");
        assert!(deref.range.is_some(), "{deref:?}");
    }

    #[test]
    fn invalid_nullable_field_access_reports_a_diagnostic_without_crashing_mir_queries() {
        let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                maybe : ?Pair = None
                return maybe.left
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let diagnostics = db.mir(source_id).diagnostics;
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.message.contains("handle it with `match` first")),
            "{diagnostics:?}"
        );
        let _ = db.mir(source_id);
    }

    #[test]
    fn goto_definition_finds_local_binding_and_param() {
        let source = r#"
            ; proc note
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let input_use = source.find("input\n").unwrap();
        let value_use = source.rfind("value").unwrap();
        let input_def = source.find("input: mut i64").unwrap();
        let value_def = source.find("value ::").unwrap();

        assert_eq!(
            db.definition_at(source_id, input_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string()),
                source_path: Some("<test>".to_string()),
                span: Span::new(input_def, input_def + "input".len()),
            })
        );
        assert_eq!(db.definition_note_at(source_id, input_use), None);
        assert_eq!(
            db.definition_at(source_id, value_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string()),
                source_path: Some("<test>".to_string()),
                span: Span::new(value_def, value_def + "value".len()),
            })
        );
        assert_eq!(
            db.definition_note_at(source_id, value_use),
            Some("value note".to_string())
        );
    }

    #[test]
    fn hover_returns_type_and_note() {
        let source = r#"
            ; proc note
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let input_use = source.find("input\n").unwrap();
        let value_use = source.rfind("value").unwrap();
        let value_def = source.find("value ::").unwrap();

        assert_eq!(
            db.hover_at(source_id, input_use),
            Some(HoverInfo {
                ty: "i64".to_string(),
                value: None,
                note: None,
                definition: Some(DefinitionLocation {
                    module_key: ModuleKey::SourcePath("<test>".to_string()),
                    source_path: Some("<test>".to_string()),
                    span: Span::new(
                        source.find("input: mut i64").unwrap(),
                        source.find("input: mut i64").unwrap() + "input".len()
                    ),
                }),
            })
        );
        assert_eq!(
            db.hover_at(source_id, value_use),
            Some(HoverInfo {
                ty: "i64".to_string(),
                value: None,
                note: Some("value note".to_string()),
                definition: Some(DefinitionLocation {
                    module_key: ModuleKey::SourcePath("<test>".to_string()),
                    source_path: Some("<test>".to_string()),
                    span: Span::new(value_def, value_def + "value".len()),
                }),
            })
        );
    }

    #[test]
    fn goto_definition_and_hover_work_for_struct_type_references() {
        let source = r#"
            ; vector note
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc(
                input: mut Vec2,
            ) Vec2 {
                point : Vec2 : input
                return point
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let struct_def = source.find("Vec2 :: struct").unwrap();
        let param_ty_use = source.find("Vec2,\n").unwrap();
        let return_ty_use = source
            .rfind("Vec2 {")
            .unwrap_or_else(|| source.find(") Vec2 {").unwrap() + 2);
        let binding_ty_use = source.find("Vec2 : input").unwrap();

        assert_eq!(
            db.definition_at(source_id, param_ty_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string()),
                source_path: Some("<test>".to_string()),
                span: Span::new(struct_def, struct_def + "Vec2".len()),
            })
        );
        assert_eq!(
            db.definition_at(source_id, return_ty_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string()),
                source_path: Some("<test>".to_string()),
                span: Span::new(struct_def, struct_def + "Vec2".len()),
            })
        );
        assert_eq!(
            db.definition_at(source_id, binding_ty_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string()),
                source_path: Some("<test>".to_string()),
                span: Span::new(struct_def, struct_def + "Vec2".len()),
            })
        );
        assert_eq!(
            db.hover_at(source_id, binding_ty_use),
            Some(HoverInfo {
                ty: "type".to_string(),
                value: None,
                note: Some("vector note".to_string()),
                definition: Some(DefinitionLocation {
                    module_key: ModuleKey::SourcePath("<test>".to_string()),
                    source_path: Some("<test>".to_string()),
                    span: Span::new(struct_def, struct_def + "Vec2".len()),
                }),
            })
        );
    }

    #[test]
    fn goto_definition_and_hover_work_for_container_members() {
        let source = r#"
            Vec2 :: struct {
                x : i64,

                ; zero note
                zero :: proc() i64 {
                    return 0
                }
            }

            main :: proc() i64 {
                value :: Vec2.zero
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let member_def = source.find("zero :: proc").unwrap();
        let member_use = source.rfind("zero").unwrap();

        assert_eq!(
            db.definition_at(source_id, member_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string()),
                source_path: Some("<test>".to_string()),
                span: Span::new(member_def, member_def + "zero".len()),
            })
        );
        assert_eq!(
            db.hover_at(source_id, member_use),
            Some(HoverInfo {
                ty: "proc() i64".to_string(),
                value: Some("Vec2.zero".to_string()),
                note: Some("zero note".to_string()),
                definition: Some(DefinitionLocation {
                    module_key: ModuleKey::SourcePath("<test>".to_string()),
                    source_path: Some("<test>".to_string()),
                    span: Span::new(member_def, member_def + "zero".len()),
                }),
            })
        );
    }

    #[test]
    fn resolves_builtin_import_aliases_without_using_the_alias_as_identity() {
        let source = r#"
            main :: proc() {
                std :: @import("std")
                debug :: std.debug
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let member_use = source.find("std.debug").unwrap() + "std.".len();
        let hover = db.hover_at(source_id, member_use).unwrap();
        assert_eq!(hover.ty, "module");
        let typed = db.full_typed_module(source_id).value;
        let Decl::Proc(proc) = &typed.module.decls[0] else {
            panic!("expected proc");
        };
        let ysa_sema::Stmt::Bind { binding, value, .. } = &proc.body.statements[0] else {
            panic!("expected import binding");
        };
        assert_eq!(binding.name, "std");
        assert_eq!(
            value.ty,
            Type::Module(CanonicalPath::new(ModuleKey::SourcePath(
                standard_library_source_path()
            )))
        );
    }

    #[test]
    fn resolves_source_import_members_across_loaded_files() {
        let main = r#"
            main :: proc() {
                math :: @import("./math.ysa")
                add :: math.add
            }
        "#;
        let math = r#"
            ; add note
            add :: proc() i64 {
                return 1
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let member_use = main.find("math.add").unwrap() + "math.".len();
        assert_eq!(
            db.definition_at(main_id, member_use),
            Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("src/math.ysa".to_string()),
                source_path: Some("src/math.ysa".to_string()),
                span: Span::new(
                    math.find("add :: proc").unwrap(),
                    math.find("add :: proc").unwrap() + "add".len()
                ),
            })
        );

        let typed = db.full_typed_module(main_id).value;
        let Decl::Proc(proc) = &typed.module.decls[0] else {
            panic!("expected proc");
        };
        let ysa_sema::Stmt::Bind { value, .. } = &proc.body.statements[1] else {
            panic!("expected imported member binding");
        };
        assert_eq!(
            value.ty,
            Type::Proc {
                params: Vec::new(),
                return_type: Arc::new(Type::I64),
            }
        );
    }

    #[test]
    fn resolves_source_imported_module_const_alias_members() {
        let main = r#"
            main :: proc() i32 {
                math :: @import("./math.ysa")
                return math.Name.Value
            }
        "#;
        let math = r#"
            Name :: @This()
            Value :: 42
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let typed = db.full_typed_module(main_id).value;
        let Decl::Proc(proc) = &typed.module.decls[0] else {
            panic!("expected proc");
        };
        let ysa_sema::Stmt::Return {
            value: Some(expr), ..
        } = &proc.body.statements[1]
        else {
            panic!("expected return");
        };
        assert_eq!(expr.const_value, Some(Value::Int(42)));
    }

    #[test]
    fn resolves_nested_imported_container_members() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.Outer.Inner.Value
            }
        "#;
        let math = r#"
            Outer :: struct {
                Inner :: struct {
                    Value :: 42
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let typed = db.full_typed_module(main_id).value;
        let Decl::Proc(proc) = &typed.module.decls[1] else {
            panic!("expected proc");
        };
        let ysa_sema::Stmt::Return {
            value: Some(expr), ..
        } = &proc.body.statements[0]
        else {
            panic!("expected return");
        };
        assert_eq!(expr.const_value, Some(Value::Int(42)));
    }

    #[test]
    fn resolves_imported_container_methods() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.Counter.answer()
            }
        "#;
        let math = r#"
            Counter :: struct {
                answer :: proc() i32 {
                    return 42
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_proc_calls_and_value_methods() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.make_pair().sum()
            }
        "#;
        let math = r#"
            Pair :: struct {
                left : i32,
                right : i32,

                sum :: proc(self: Pair) i32 {
                    return self.left + self.right
                }
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_aggregates_passed_to_imported_procs() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                pair := math.make_pair()
                return math.sum_pair(pair)
            }
        "#;
        let math = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            sum_pair :: proc(pair: Pair) i32 {
                return pair.left + pair.right
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_tag_values_and_matches() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                value := math.make_answer()
                match value {
                    .int |value| => {
                        return value
                    }
                    .empty => {
                        return 0
                    }
                }
            }
        "#;
        let math = r#"
            Answer :: tag {
                empty : void,
                int : i32,
            }

            make_answer :: proc() Answer {
                return Answer.int{42}
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_error_unions() {
        let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                value := math.parse() catch |err| {
                    match err {
                        .invalid => {
                            give 0
                        }
                    }
                }
                return value
            }
        "#;
        let math = r#"
            ParseError :: error {
                invalid,
            }

            parse :: proc() ParseError!i32 {
                return 42
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_struct_type_aliases_in_params_and_returns() {
        let main = r#"
            math :: @import("./math.ysa")
            Pair :: math.Pair

            sum_pair :: proc(pair: Pair) i32 {
                return pair.left + pair.right
            }

            make_local :: proc() Pair {
                return math.make_pair()
            }

            main :: proc() i32 {
                pair : Pair = make_local()
                return sum_pair(pair)
            }
        "#;
        let math = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_comptime_type_calls_in_typed_positions() {
        let main = r#"
            math :: @import("./math.ysa")

            sum_pair :: proc(pair: math.Pair(i32)) i32 {
                return pair.left + pair.right
            }

            main :: proc() i32 {
                pair : math.Pair(i32) = math.make_pair()
                return sum_pair(pair)
            }
        "#;
        let math = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            make_pair :: proc() Pair(i32) {
                return Pair(i32).{
                    left: 20,
                    right: 22,
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_nested_comptime_type_calls_in_typed_positions() {
        let main = r#"
            math :: @import("./math.ysa")

            sum_pair :: proc(pair: math.Types.Pair(i32)) i32 {
                return pair.left + pair.right
            }

            main :: proc() i32 {
                pair : math.Types.Pair(i32) = math.make_pair()
                return sum_pair(pair)
            }
        "#;
        let math = r#"
            Types :: struct {
                Pair :: comptime proc(T: type) type {
                    return struct {
                        left : T,
                        right : T,
                    }
                }
            }

            make_pair :: proc() Types.Pair(i32) {
                return Types.Pair(i32).{
                    left: 20,
                    right: 22,
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_tag_type_aliases_in_params() {
        let main = r#"
            math :: @import("./math.ysa")
            Answer :: math.Answer

            unwrap :: proc(value: Answer) i32 {
                match value {
                    .int |item| => {
                        return item
                    }
                    .empty => {
                        return 0
                    }
                }
            }

            main :: proc() i32 {
                return unwrap(math.make_answer())
            }
        "#;
        let math = r#"
            Answer :: tag {
                empty : void,
                int : i32,
            }

            make_answer :: proc() Answer {
                return Answer.int{42}
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn resolves_imported_error_type_aliases_in_returns() {
        let main = r#"
            math :: @import("./math.ysa")
            ParseError :: math.ParseError

            run :: proc() ParseError!i32 {
                return math.parse()
            }

            fail :: proc() ParseError!i32 {
                return ParseError.invalid
            }

            main :: proc() i32 {
                value := fail() catch |err| {
                    match err {
                        .invalid => {
                            give 0
                        }
                    }
                }
                return value
            }
        "#;
        let math = r#"
            ParseError :: error {
                invalid,
            }

            parse :: proc() ParseError!i32 {
                return 42
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let typed = db.full_typed_module(main_id).value;
        let run = typed
            .module
            .decls
            .iter()
            .find_map(|decl| match decl {
                Decl::Proc(proc) if proc.name == "run" => Some(proc),
                _ => None,
            })
            .unwrap();
        let Type::ErrorUnion { error, payload } = &run.return_type else {
            panic!("expected error union return");
        };
        assert!(matches!(payload.as_ref(), Type::I32));
        assert!(
            matches!(error.as_ref(), Type::Aggregate(aggregate)
                if aggregate.name == "ParseError"
                    && aggregate.module_key == Some(ModuleKey::SourcePath("src/math.ysa".to_string()))
            ),
            "{error:?}"
        );
    }

    #[test]
    fn validates_direct_protocol_conformance_with_self_signatures() {
        let source = r#"
            Equatable :: protocol {
                same :: proc(self: Self, other: Self) bool
            }

            Point :: struct {
                x : i32,

                same :: proc(self: Point, other: Point) bool {
                    return self.x == other.x
                }
            }

            check :: proc(T: @conforms(Equatable), left: T, right: T) bool {
                return left.same(right)
            }

            main :: proc() i32 {
                left :: Point.{ x: 1 }
                right :: Point.{ x: 1 }
                match check(Point, left, right) {
                    true => {
                        return 1
                    }
                    false => {
                        return 0
                    }
                }
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let diagnostics = db.mir_diagnostics(source_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn validates_imported_container_member_protocol_conformance() {
        let main = r#"
            math :: @import("./math.ysa")

            Equatable :: protocol {
                same :: proc(self: Self, other: Self) bool
            }

            check :: proc(T: @conforms(Equatable), left: T, right: T) bool {
                return left.same(right)
            }

            main :: proc() i32 {
                left :: math.Point.{ x: 1 }
                right :: math.Point.{ x: 2 }
                match check(math.Point, left, right) {
                    true => {
                        return 1
                    }
                    false => {
                        return 0
                    }
                }
            }
        "#;
        let math = r#"
            Point :: struct {
                x : i32,

                same :: proc(self: Point, other: Point) bool {
                    return self.x == other.x
                }
            }
        "#;

        let mut db = Database::new();
        let main_id = db.insert_source("src/main.ysa", main);
        db.insert_source("src/math.ysa", math);

        let diagnostics = db.mir_diagnostics(main_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn reachable_graph_keeps_multiple_specializations_of_same_proc() {
        let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                left :: identity(i32, 20)
                right :: identity(u64, 22)
                return left + @intCast(i32, right)
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let diagnostics = db.mir_diagnostics(source_id);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");

        let reachable = reachable_typed_modules_query(&db, db.lookup_source(source_id));
        let module = reachable
            .iter()
            .find(|module| module.source == db.lookup_source(source_id))
            .unwrap();
        let mut instantiated = module
            .typed
            .module
            .decls
            .iter()
            .filter_map(|decl| match decl {
                Decl::Proc(proc)
                    if proc.name == "identity" && proc.canonical_path.instantiation.is_some() =>
                {
                    Some(proc.return_type.display())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        instantiated.sort();

        assert_eq!(instantiated, vec!["i32", "u64"]);
    }

    #[test]
    fn specialized_proc_body_diagnostics_point_to_generic_source() {
        let source = r#"
            bad :: proc(T: type, value: T) T {
                return true
            }

            main :: proc() i32 {
                return bad(i32, 1)
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let diagnostics = db.located_mir_diagnostics(source_id);
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
            .unwrap_or_else(|| panic!("expected specialized return diagnostic: {diagnostics:?}"));
        let true_expr = source.find("true").unwrap();

        assert_eq!(
            diagnostic.span,
            Some(Span::new(true_expr, true_expr + "true".len()))
        );
        assert_eq!(diagnostic.range.as_ref().unwrap().start.line, 3);
    }

    #[test]
    fn hover_reports_slice_and_pointer_types() {
        let source = r#"
            main :: proc(
                bytes: []u8,
            ) u64 {
                length : u64 : bytes.len
                head : [*]u8 : bytes.ptr
                return length
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let len_use = source.find("bytes.len").unwrap() + "bytes.".len();
        let ptr_use = source.find("bytes.ptr").unwrap() + "bytes.".len();

        assert_eq!(db.hover_at(source_id, len_use).unwrap().ty, "u64");
        assert_eq!(db.hover_at(source_id, ptr_use).unwrap().ty, "[*]u8");
    }

    #[test]
    fn mir_query_does_not_panic_on_struct_type_literals_in_proc_bodies() {
        let source = r#"
            main :: proc() {
                t :: struct {
                    x : i32,
                }
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let mir = db.mir(source_id).value;

        assert_eq!(mir.functions.len(), 1);
        assert!(!mir.functions[0].blocks.is_empty());
    }

    #[test]
    fn mir_query_does_not_panic_on_import_aliases_in_proc_bodies() {
        let source = r#"
            main :: proc() i32 {
                std :: @import("std")
                debug :: std.debug
                value : i32 = 7
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let mir = db.mir(source_id).value;

        assert_eq!(mir.functions.len(), 1);
        assert!(!mir.functions[0].blocks.is_empty());
    }
}
