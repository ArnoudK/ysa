use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::Arc,
};

mod ide;
mod program_graph;

pub use ide::{
    CompletionItem, DefinitionLocation, HoverInfo, LineColumn, LocatedDiagnostic, LspWorkspace,
    SourceRange,
};
use ide::{display_type, display_value, locate_diagnostic};
use program_graph::program_graph_query;
#[cfg(test)]
use program_graph::reachable_typed_modules_query;
use salsa::Setter;
use ysa_diagnostics::{Diagnostic, SourceFile, Span};
use ysa_midend::optimize;
use ysa_mir::{MirModule, lower_to_mir_with_imports};
use ysa_sema::{
    CanonicalPath, ComptimeModuleInput, Decl, DeclHead, DeclaredModule, ElaboratedModule,
    ElaborationResult, Expr, ExprFact, ExprKind, GeneratedDeclSyntax, ModuleKey, ModuleRegistry,
    ParamMode, ProcBodyResult, ProcHead, RequestCollectionResult, SemanticModule, Stmt,
    StructTable, Type, TypeReference, TypedModule, Value, analyze_proc_body, build_declared_module,
    builtin_module_registry, collect_registration_requests_with_modules, collect_struct_table,
    collect_struct_table_from_heads, collect_type_references_with_heads,
    elaborate_declared_module_with_requests, elaborated_heads, source_module_decl_table,
    source_module_info, standard_library_source_path, typecheck_elaborated_module,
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
        ModuleKey::SourcePath(source.path(db).into()),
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
    extend_struct_table_from_imports(&mut struct_table, &module_registry);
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
            specialization_uses: Vec::new(),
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

fn generated_proc_body(
    db: &dyn Db,
    location: &program_graph::ProcLocation,
    proc_syntax: &ysa_syntax::ProcSyntax,
    canonical_path: CanonicalPath,
    origin_source: SourceProgram,
    generated_decls: &[program_graph::ReifiedGeneratedDecl],
) -> Arc<ProcBodyResult> {
    let owner_typed = typed_module_query(db, location.source);
    let origin_typed = typed_module_query(db, origin_source);
    let origin_heads = semantic_module_heads(&origin_typed.module);
    let owner_heads = semantic_module_heads(&owner_typed.module);
    let mut struct_table = collect_struct_table_from_heads(origin_heads.iter());
    extend_struct_table_from_heads(&mut struct_table, owner_heads.iter());
    let generated_heads = generated_decls
        .iter()
        .filter(|decl| decl.owner == location.source)
        .map(|decl| decl_head_from_decl(&decl.decl))
        .collect::<Vec<_>>();
    extend_struct_table_from_heads(&mut struct_table, generated_heads.iter());
    let decl_table = source_module_decl_table(&origin_typed.module);
    let module_registry = imported_module_registry_query(db, origin_source);
    extend_struct_table_from_imports(&mut struct_table, &module_registry);
    let mut analysis_head = location.analysis_head().clone();
    analysis_head.canonical_path = canonical_path.clone();
    let mut emitted_head = location.head.as_ref().clone();
    emitted_head.canonical_path = canonical_path.clone();
    let generated_head = DeclHead::Proc(analysis_head.clone());
    let mut head_refs = vec![&generated_head];
    head_refs.extend(origin_heads.iter());
    head_refs.extend(generated_heads.iter());
    head_refs.extend(owner_heads.iter());
    let mut analyzed = analyze_proc_body(
        proc_syntax,
        &analysis_head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    );
    analyzed.proc.decl_id = emitted_head.decl_id;
    analyzed.proc.container_id = emitted_head.container_id;
    analyzed.proc.canonical_path = emitted_head.canonical_path;
    analyzed.proc.name = emitted_head.name;
    analyzed.proc.definition_span = emitted_head.definition_span;
    analyzed.proc.note = emitted_head.note;
    analyzed.proc.comptime = emitted_head.comptime;
    analyzed.proc.params = emitted_head.params;
    analyzed.proc.return_type = emitted_head.return_type;
    Arc::new(analyzed)
}

fn extend_struct_table_from_heads<'a>(
    table: &mut StructTable,
    heads: impl IntoIterator<Item = &'a DeclHead>,
) {
    for info in collect_struct_table_from_heads(heads).iter() {
        table.insert(info.clone());
    }
}

fn extend_struct_table_from_imports(table: &mut StructTable, module_registry: &ModuleRegistry) {
    for module in module_registry.values() {
        for info in module.structs.iter() {
            table.insert(info.clone());
        }
    }
}

fn decl_head_from_decl(decl: &Decl) -> DeclHead {
    match decl {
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
    }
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
        specialization_uses: Vec::new(),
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
            canonical_path: {
                let mut segments = ysa_sema::CanonicalPathSegments::new();
                segments.push(Arc::from(format!("proc#{proc_index}")));
                CanonicalPath {
                    module: ModuleKey::Synthetic("missing-proc".to_string().into()),
                    segments,
                    instantiation: None,
                }
            },
            name: format!("proc#{proc_index}"),
            definition_span: span.unwrap_or(Span { start: 0, end: 0 }),
            note: None,
            comptime: false,
            params: ysa_sema::ProcParams::new(),
            return_type: Type::Unknown,
            body: ysa_sema::Block {
                statements: Vec::new(),
            },
        },
        expr_facts: Vec::new(),
        specialization_uses: Vec::new(),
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
    let diagnostics = merged_diagnostics([
        elaborated.diagnostics.as_slice(),
        typed.diagnostics.as_slice(),
        semantic_diagnostics.as_slice(),
    ]);
    Arc::new(TypedModule {
        diagnostics,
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
    let diagnostics = merged_diagnostics([
        elaborated.diagnostics.as_slice(),
        typed.diagnostics.as_slice(),
        semantic_diagnostics.as_slice(),
    ]);
    Arc::new(TypedModule {
        diagnostics,
        module: typed.module,
    })
}

#[salsa::tracked]
fn final_typed_module_query(db: &dyn Db, source: SourceProgram) -> Arc<TypedModule> {
    let full = typed_module_query(db, source);
    let graph = program_graph_query(db, source);
    let Some(graph_module) = graph.modules.iter().find(|module| module.source == source) else {
        return full;
    };
    let mut merged = full.as_ref().clone();
    for decl in &graph_module.typed.module.decls {
        let graph_path = decl_canonical_path(decl);
        if let Some(existing) = merged
            .module
            .decls
            .iter()
            .position(|existing| decl_canonical_path(existing) == graph_path)
        {
            merged.module.decls[existing] = decl.clone();
        } else {
            merged.module.decls.push(decl.clone());
        }
    }
    merged.diagnostics = dedup_diagnostics(merged_diagnostics([
        merged.diagnostics.as_slice(),
        graph_module.typed.diagnostics.as_slice(),
    ]));
    Arc::new(merged)
}

fn decl_canonical_path(decl: &Decl) -> &CanonicalPath {
    match decl {
        Decl::Struct(item) => &item.canonical_path,
        Decl::Protocol(item) => &item.canonical_path,
        Decl::Const(item) => &item.canonical_path,
        Decl::Proc(item) => &item.canonical_path,
    }
}

fn resolved_expr_at(
    block: &ysa_sema::Block,
    byte_offset: usize,
) -> Option<&ysa_sema::ResolvedName> {
    for statement in &block.statements {
        if let Some(resolved) = resolved_expr_at_stmt(statement, byte_offset) {
            return Some(resolved);
        }
    }
    None
}

fn resolved_expr_at_stmt(statement: &Stmt, byte_offset: usize) -> Option<&ysa_sema::ResolvedName> {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            resolved_expr_at_expr(value, byte_offset)
        }
        Stmt::Match { value, arms, .. } => {
            resolved_expr_at_expr(value, byte_offset).or_else(|| {
                arms.iter()
                    .find_map(|arm| resolved_expr_at(&arm.block, byte_offset))
            })
        }
        Stmt::For(statement) => {
            let source = match &statement.source {
                ysa_sema::ForSource::Slice { value, .. } => {
                    resolved_expr_at_expr(value, byte_offset)
                }
                ysa_sema::ForSource::Range { start, end, .. } => {
                    resolved_expr_at_expr(start, byte_offset)
                        .or_else(|| resolved_expr_at_expr(end, byte_offset))
                }
            };
            source.or_else(|| resolved_expr_at(&statement.body, byte_offset))
        }
        Stmt::While(statement) => resolved_expr_at_expr(&statement.condition, byte_offset)
            .or_else(|| resolved_expr_at(&statement.body, byte_offset)),
        Stmt::Defer(block) => resolved_expr_at(block, byte_offset),
        Stmt::Return { value, .. } => value
            .as_ref()
            .and_then(|value| resolved_expr_at_expr(value, byte_offset)),
        Stmt::Expr(expr) => resolved_expr_at_expr(expr, byte_offset),
        Stmt::Break { .. } | Stmt::Continue { .. } => None,
    }
}

fn resolved_expr_at_expr(expr: &Expr, byte_offset: usize) -> Option<&ysa_sema::ResolvedName> {
    let self_match = (expr.span.start <= byte_offset && byte_offset < expr.span.end)
        .then(|| expr.resolved_to.as_deref())
        .flatten();
    match &expr.kind {
        ExprKind::Call(callee, args) => args
            .iter()
            .find_map(|arg| resolved_expr_at_expr(arg, byte_offset))
            .or_else(|| resolved_expr_at_expr(callee, byte_offset))
            .or(self_match),
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner)
        | ExprKind::Field(inner, _) => resolved_expr_at_expr(inner, byte_offset).or(self_match),
        ExprKind::SliceIndex(lhs, rhs)
        | ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => resolved_expr_at_expr(lhs, byte_offset)
            .or_else(|| resolved_expr_at_expr(rhs, byte_offset))
            .or(self_match),
        ExprKind::SliceRange { base, start, end } => resolved_expr_at_expr(base, byte_offset)
            .or_else(|| resolved_expr_at_expr(start, byte_offset))
            .or_else(|| {
                end.as_ref()
                    .and_then(|end| resolved_expr_at_expr(end, byte_offset))
            })
            .or(self_match),
        ExprKind::Catch { expr, block, .. } => resolved_expr_at_expr(expr, byte_offset)
            .or_else(|| resolved_expr_at(block, byte_offset))
            .or(self_match),
        ExprKind::StructValueLiteral(fields) => fields
            .iter()
            .find_map(|field| resolved_expr_at_expr(&field.value, byte_offset))
            .or(self_match),
        ExprKind::ArrayValueLiteral(values) => values
            .iter()
            .find_map(|value| resolved_expr_at_expr(value, byte_offset))
            .or(self_match),
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .and_then(|value| resolved_expr_at_expr(value, byte_offset))
            .or(self_match),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => self_match,
    }
}

fn is_member_name_at(text: &str, byte_offset: usize) -> bool {
    let bytes = text.as_bytes();
    if byte_offset >= bytes.len() {
        return false;
    }
    let mut cursor = byte_offset;
    while cursor > 0 && bytes[cursor - 1].is_ascii_whitespace() {
        cursor -= 1;
    }
    cursor > 0 && bytes[cursor - 1] == b'.'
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
    let graph = program_graph_query(db, source);
    let typed = graph
        .modules
        .iter()
        .find(|module| module.source == source)
        .map(|module| module.typed.as_ref().clone())
        .unwrap_or_else(|| typed_module_query(db, source).as_ref().clone());
    let mut mir = lower_to_mir_with_imports(
        &typed.module,
        graph
            .modules
            .iter()
            .filter(move |module| module.source != source)
            .map(|module| &module.typed.module),
    );
    mir.line_starts = compute_line_starts(&source.text(db));
    Arc::new(optimize(mir))
}

fn canonical_path_without_instantiation(path: &CanonicalPath) -> CanonicalPath {
    let mut base = path.clone();
    base.instantiation = None;
    base
}

#[salsa::tracked]
fn mir_diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let graph = program_graph_query(db, source);
    let total_len = graph
        .modules
        .iter()
        .map(|module| module.typed.diagnostics.len())
        .sum();
    let mut diagnostics = Vec::with_capacity(total_len);
    for module in &graph.modules {
        diagnostics.extend_from_slice(&module.typed.diagnostics);
    }
    Arc::new(dedup_diagnostics(diagnostics))
}

#[salsa::tracked]
fn diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    let typed = typed_module_query(db, source);
    diagnostics.extend_from_slice(&typed.diagnostics);
    Arc::new(dedup_diagnostics(diagnostics))
}

#[salsa::tracked]
fn full_diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    let typed = typed_module_query(db, source);
    diagnostics.extend_from_slice(&typed.diagnostics);
    let graph = program_graph_query(db, source);
    for module in &graph.modules {
        diagnostics.extend_from_slice(&module.typed.diagnostics);
    }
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

fn merged_diagnostics<const N: usize>(sources: [&[Diagnostic]; N]) -> Vec<Diagnostic> {
    let total_len = sources.iter().map(|source| source.len()).sum();
    let mut diagnostics = Vec::with_capacity(total_len);
    for source in sources {
        diagnostics.extend_from_slice(source);
    }
    diagnostics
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
    nth_proc_syntax(&module.items, &mut (proc_position as u32))
}

fn collect_import_paths(db: &dyn Db, source: SourceProgram) -> Vec<String> {
    let mut imports = Vec::new();
    let current_path = source.path(db);
    for item in &parse_query(db, source).module.items {
        collect_import_paths_from_item(item, &current_path, &mut imports);
    }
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
    let mut visited = HashSet::new();
    let mut ordered = Vec::new();
    collect_imported_source_programs_recursive(db, source, &mut visited, &mut ordered);
    ordered
}

fn collect_imported_source_programs_recursive(
    db: &dyn Db,
    source: SourceProgram,
    visited: &mut HashSet<String>,
    ordered: &mut Vec<SourceProgram>,
) {
    for import_source in imported_source_programs(db, source) {
        let path = import_source.path(db);
        if !visited.insert(path.clone()) {
            continue;
        }
        ordered.push(import_source);
        collect_imported_source_programs_recursive(db, import_source, visited, ordered);
    }
}

fn collect_import_paths_from_item(
    item: &ysa_syntax::ItemSyntax,
    current_path: &str,
    imports: &mut Vec<String>,
) {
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
                    collect_import_paths_from_item(item, current_path, imports);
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
                && builtin.kind == ysa_syntax::BuiltinKind::Import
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

fn nth_proc_syntax<'a>(
    items: &'a [ysa_syntax::ItemSyntax],
    remaining: &mut u32,
) -> Option<&'a ysa_syntax::ProcSyntax> {
    for item in items {
        match item {
            ysa_syntax::ItemSyntax::Directive(_) => {}
            ysa_syntax::ItemSyntax::Proc(proc) => {
                if *remaining == 0 {
                    return Some(proc);
                }
                *remaining -= 1;
            }
            ysa_syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let ysa_syntax::StructMemberSyntax::Item(item) = member
                        && let Some(proc) = nth_proc_syntax(std::slice::from_ref(item), remaining)
                    {
                        return Some(proc);
                    }
                }
            }
            ysa_syntax::ItemSyntax::Const(_) => {}
            ysa_syntax::ItemSyntax::Tag(_)
            | ysa_syntax::ItemSyntax::Error(_)
            | ysa_syntax::ItemSyntax::Protocol(_) => {}
        }
    }
    None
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
        let parsed = parse_query(self, source);
        let requests = registration_requests_query(self, source);
        QueryResult {
            value: elaborated.clone(),
            diagnostics: merged_diagnostics([
                parsed.diagnostics.as_slice(),
                requests.diagnostics.as_slice(),
                elaborated.diagnostics.as_slice(),
            ]),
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
        let typed = final_typed_module_query(self, source);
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
        let parsed = parse_query(self, source);
        QueryResult {
            value: requests.clone(),
            diagnostics: merged_diagnostics([
                parsed.diagnostics.as_slice(),
                requests.diagnostics.as_slice(),
            ]),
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
        let current_module = ModuleKey::SourcePath(source.path(self).into());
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
        let typed_heads = semantic_module_heads(&typed.module);
        for head in heads.iter() {
            if let DeclHead::Proc(proc_head) = head {
                let Some(index) = typed_heads.iter().position(|typed_head| {
                    matches!(typed_head, DeclHead::Proc(typed_proc) if typed_proc.canonical_path == proc_head.canonical_path)
                }) else {
                    continue;
                };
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
        let final_typed = final_typed_module_query(self, source);
        for decl in &final_typed.module.decls {
            let Decl::Proc(proc) = decl else {
                continue;
            };
            if let Some(resolved) = resolved_expr_at(&proc.body, byte_offset) {
                return Some(
                    self.definition_location(current_module.clone(), resolved.definition_span),
                );
            }
        }
        if is_member_name_at(&source.text(self), byte_offset)
            && let Some(reference) = type_references_query(self, source)
                .iter()
                .filter(|reference| reference.span.end <= byte_offset)
                .max_by_key(|reference| reference.span.start)
        {
            return Some(
                self.definition_location(current_module.clone(), reference.definition_span),
            );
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
                ModuleKey::SourcePath(source.path(self).into()),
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
            ModuleKey::SourcePath(path) => Some(path.to_string()),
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
            ModuleKey::SourcePath(path) => Some(path.to_string()),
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
mod tests;
