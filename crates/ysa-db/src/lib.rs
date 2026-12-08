//! Incremental compiler database and IDE query APIs.
use std::{collections::HashSet, io, sync::Arc};

mod assertion_checks;
mod checks;
mod mir_lowering;
mod mir_source;
pub mod project;
pub use checks::BuildChecks;
mod completion_context;
mod completions;
mod effects;
mod ide;
mod ide_project;
mod ide_queries;
mod module_registry;
mod native_abi_checks;
mod program_graph;
mod semantic_context;
mod source;
pub mod source_loading;
mod test_entry;

use completion_context::{
    builtin_prefix_at, collect_local_completions_from_block, completion_struct_table,
    expected_type_for_inferred_member, identifier_prefix_at, inferred_member_prefix_at,
    member_completion_context, tag_variant_completions,
};
use completions::builtin_completions;
pub use effects::RuntimeEffectsQueryResult;
pub use ide::{
    CodeAction, CompletionItem, DefinitionLocation, HoverInfo, InlayHint, LineColumn,
    LocatedDiagnostic, LspWorkspace, SemanticToken, SemanticTokenKind, SignatureHelp, SourceRange,
};
use ide::{display_type, display_value, locate_diagnostic};
use module_registry::imported_module_registry_query;
use program_graph::{duplicate_native_export_diagnostics, program_graph_query};
use salsa::Setter;
use semantic_context::{module_context_query, procedure_input_query};
pub use source::{QueryResult, SourceId};
use source::{
    SourceCatalog, SourceInput, SourceProgram, SourcePrograms, diagnostic_source_path, parse_query,
};
use ysa_diagnostics::{Diagnostic, ProcSyntaxAction, SourceFile, Span};
use ysa_midend::optimize;
use ysa_mir::MirModule;
use ysa_sema::sema_visit::SemaVisitor;
use ysa_sema::{
    BuiltinRuntime, CanonicalPath, ComptimeModuleInput, Decl, DeclHead, DeclaredModule,
    ElaboratedModule, ElaborationResult, Expr, ExprFact, GeneratedDeclSyntax, ModuleId, ModuleKey,
    ModuleRegistry, ModuleRoots, ParamMode, ProcBodyAnalysisContext, ProcBodyResult, ProcHead,
    RequestCollectionResult, StdRoot, StructTable, Type, TypeReference, TypeReferenceModule,
    TypedModule, Value, analyze_proc_body, analyze_proc_body_with_context, build_declared_module,
    builtin_module_path, builtin_module_source_for_runtime,
    collect_registration_requests_with_modules, collect_type_references,
    elaborate_declared_module_with_requests, elaborated_heads, extend_struct_table_from_decls,
    source_module_decl_table, standard_library_source_path, struct_table_from_decls_with_imports,
    typecheck_elaborated_module, typecheck_elaborated_module_headers, validate_reference_safety,
    validate_semantic_module,
};
use ysa_syntax::ModuleSyntax;
use ysa_syntax::syntax_visit::{self, SyntaxVisitor};
use ysa_target::Target;

/// Result of MIR construction. Invalid MIR is reported as a diagnostic and no
/// module is exposed to later compiler stages.
#[derive(Clone, Debug)]
pub struct MirQueryResult {
    /// Validated and optimized MIR, when construction succeeded.
    pub value: Option<Arc<MirModule>>,
    /// Source diagnostics from semantic analysis and MIR construction.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MirPipelineResult {
    mir: Option<Arc<MirModule>>,
    diagnostic: Option<Diagnostic>,
}

fn query_index(index: usize, context: &str) -> u32 {
    u32::try_from(index)
        .unwrap_or_else(|_| panic!("{context} exceeds the supported u32 query index space"))
}

#[salsa::tracked]
fn declared_module_query(db: &dyn Db, source: SourceProgram) -> Arc<DeclaredModule> {
    let parsed = parse_query(db, source);
    let source_path = source.path(db);
    let source_id = db.source_id_by_path(&source_path).unwrap_or_else(|| {
        panic!("source `{source_path}` is missing from the source registry during declaration")
    });
    Arc::new(build_declared_module(
        &parsed.module,
        ModuleId(source_id.0),
        ModuleKey::SourcePath(source_path.into()),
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
    Arc::new(collect_registration_requests_with_modules(
        ComptimeModuleInput {
            module: &parsed.module,
            declared: &declared,
        },
        imported_modules
            .iter()
            .map(|(parsed, declared)| ComptimeModuleInput {
                module: &parsed.module,
                declared,
            }),
        db.module_roots(),
    ))
}

#[salsa::tracked]
fn elaborated_module_query(db: &dyn Db, source: SourceProgram) -> Arc<ElaborationResult> {
    let declared = declared_module_query(db, source);
    let requests = registration_requests_query(db, source);
    let mut elaborated =
        elaborate_declared_module_with_requests(&declared, requests.requests.iter().cloned());
    elaborated
        .diagnostics
        .extend_from_slice(&requests.diagnostics);
    Arc::new(elaborated)
}

#[salsa::tracked]
fn proc_body_query(db: &dyn Db, source: SourceProgram, proc_index: u32) -> Arc<ProcBodyResult> {
    let input = procedure_input_query(db, source, proc_index);
    let Some(input) = input.as_ref() else {
        return Arc::new(missing_proc_body_result(
            proc_index,
            None,
            Diagnostic::expected_proc_head_at_index(proc_index, None),
        ));
    };
    let head = &input.head;
    let Some(proc_syntax) = input.syntax.as_deref() else {
        return Arc::new(empty_proc_body_for_head(
            head,
            Diagnostic::proc_syntax_incomplete(
                ProcSyntaxAction::Analyze,
                head.name.as_str(),
                Some(head.source_name.span),
            ),
        ));
    };
    if !head.comptime
        && head
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        return Arc::new(ProcBodyResult {
            proc: ysa_sema::ProcDecl::from_head_with_body(
                head,
                ysa_sema::Block {
                    statements: Vec::new(),
                },
            )
            .into(),
            expr_facts: Vec::new(),
            specialization_uses: Vec::new(),
            diagnostics: Vec::new(),
        });
    }
    let context = module_context_query(db, source);
    Arc::new(analyze_proc_body(
        proc_syntax,
        head,
        &context.structs,
        &context.declarations,
        &context.heads,
        input.module_id,
        &context.imports,
    ))
}

fn generated_proc_body(
    db: &dyn Db,
    location: &program_graph::ProcLocation<'_>,
    proc_syntax: &ysa_syntax::ProcSyntax,
    canonical_path: &CanonicalPath,
    origin_source: SourceProgram,
    generated_decls: &[program_graph::ReifiedGeneratedDecl],
    program_registry: &ModuleRegistry,
) -> Arc<ProcBodyResult> {
    let owner_typed = typed_module_query(db, location.source);
    let lexical_typed = typed_module_query(db, origin_source);
    let mut imported_structs = ysa_sema::StructTable::default();
    imported_structs.extend_from_module_registry(program_registry);
    let mut struct_table =
        struct_table_from_decls_with_imports(owner_typed.module.decls.iter(), &imported_structs);
    struct_table.extend_from(&imported_structs);
    let generated_decl_count = generated_decls
        .iter()
        .filter(|decl| decl.owner == location.source)
        .count();
    extend_struct_table_from_decls(
        &mut struct_table,
        // Type arguments can originate in another specialization's module.
        generated_decls.iter().map(|decl| &decl.decl),
    );
    let mut analysis_head = location.analysis_head().clone();
    analysis_head.canonical_path = canonical_path.clone();
    let mut emitted_head = location.head.clone();
    emitted_head.canonical_path = canonical_path.clone();
    let mut analysis_heads = Vec::with_capacity(
        1 + owner_typed.module.decls.len()
            + lexical_typed.module.decls.len()
            + generated_decl_count,
    );
    analysis_heads.push(DeclHead::Proc(Arc::new(analysis_head)));
    analysis_heads.extend(owner_typed.module.decls.iter().map(DeclHead::from));
    if origin_source != location.source {
        analysis_heads.extend(lexical_typed.module.decls.iter().map(DeclHead::from));
    }
    analysis_heads.extend(
        generated_decls
            .iter()
            .filter(|decl| decl.owner == location.source)
            .map(|decl| DeclHead::from(&decl.decl)),
    );
    let DeclHead::Proc(analysis_head) = &analysis_heads[0] else {
        panic!("program graph invariant violation: generated analysis head is not a proc");
    };
    let lexical_decl_table = source_module_decl_table(&lexical_typed.module);
    let mut analyzed = analyze_proc_body_with_context(
        proc_syntax,
        analysis_head,
        &struct_table,
        &analysis_heads,
        ProcBodyAnalysisContext::new(
            &lexical_decl_table,
            &lexical_typed.module.module_key,
            lexical_typed.module.module_id,
            analysis_head.container_id,
        )
        .with_lexical_container(
            location
                .origin_container
                .unwrap_or(analysis_head.container_id),
        ),
        program_registry,
    );
    for diagnostic in &mut analyzed.diagnostics {
        if diagnostic.source_path.is_none() {
            diagnostic.source_path = Some(origin_source.path(db));
        }
    }
    let body = std::mem::replace(
        &mut Arc::make_mut(&mut analyzed.proc).body,
        ysa_sema::Block {
            statements: Vec::new(),
        },
    );
    analyzed.proc = Arc::new(ysa_sema::ProcDecl::from_head_with_body(&emitted_head, body));
    Arc::new(analyzed)
}

fn empty_proc_body_for_head(head: &ProcHead, diagnostic: Diagnostic) -> ProcBodyResult {
    ProcBodyResult {
        proc: ysa_sema::ProcDecl::from_head_with_body(
            head,
            ysa_sema::Block {
                statements: Vec::new(),
            },
        )
        .into(),
        expr_facts: Vec::new(),
        specialization_uses: Vec::new(),
        diagnostics: vec![diagnostic],
    }
}

fn missing_proc_body_result(
    proc_index: u32,
    span: Option<Span>,
    diagnostic: Diagnostic,
) -> ProcBodyResult {
    let definition_span = span.unwrap_or(Span { start: 0, end: 0 });
    let name = format!("proc#{proc_index}");
    let mut interner = ysa_sema::SymbolInterner::new();
    let head = ysa_sema::ProcHead {
        decl_id: ysa_sema::DeclId(proc_index),
        origin_decl_id: None,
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
        source_name: interner.name(&name, definition_span),
        name: name.into(),
        visibility: ysa_sema::Visibility::Private,
        note: None,
        comptime: false,
        params: ysa_sema::ProcParams::new(),
        return_type: Type::Unknown,
    };
    ProcBodyResult {
        proc: ysa_sema::ProcDecl::from_head_with_body(
            &head,
            ysa_sema::Block {
                statements: Vec::new(),
            },
        )
        .into(),
        expr_facts: Vec::new(),
        specialization_uses: Vec::new(),
        diagnostics: vec![diagnostic],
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
        parsed.diagnostics.as_slice(),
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
        parsed.diagnostics.as_slice(),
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
    let graph_decl_paths = graph_module
        .typed
        .module
        .decls
        .iter()
        .map(decl_canonical_path)
        .collect::<HashSet<_>>();
    let has_missing_header_decl = full.module.decls.iter().any(|decl| {
        let path = decl_canonical_path(decl);
        !graph_decl_paths.contains(path)
    });
    if !has_missing_header_decl {
        return Arc::clone(&graph_module.typed);
    }

    let mut merged = graph_module.typed.as_ref().clone();
    merged.module.decls.extend(
        full.module
            .decls
            .iter()
            .filter(|decl| {
                let path = decl_canonical_path(decl);
                !graph_decl_paths.contains(path)
            })
            .cloned(),
    );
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
    let mut collector = ResolvedExprAt {
        byte_offset,
        resolved: None,
    };
    collector.visit_block(block);
    collector.resolved
}

struct ResolvedExprAt<'a> {
    byte_offset: usize,
    resolved: Option<&'a ysa_sema::ResolvedName>,
}

impl<'a> SemaVisitor<'a> for ResolvedExprAt<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if expr.span.start <= self.byte_offset
            && self.byte_offset < expr.span.end
            && let Some(resolved) = expr.resolved_to.as_deref()
        {
            self.resolved = Some(resolved);
        }
        ysa_sema::sema_visit::walk_expr(self, expr);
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
fn type_references_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<TypeReference>> {
    let parsed = parse_query(db, source);
    let typed = typed_module_query(db, source);
    // The module context's declaration table carries the module's real
    // `ModuleId` and header-typed import constants, which qualified type paths
    // such as `geometry.Point` resolve through.
    let context = module_context_query(db, source);
    let mut imported_structs = StructTable::default();
    imported_structs.extend_from_module_registry(&context.imports);
    // Local aggregates only: imported aggregates resolve through the import
    // registry, so a reference always reports the module that declares its target.
    let local_structs =
        struct_table_from_decls_with_imports(typed.module.decls.iter(), &imported_structs);
    Arc::new(collect_type_references(
        &parsed.module,
        &local_structs,
        &context.declarations,
        TypeReferenceModule {
            module_key: &typed.module.module_key,
            imports: &context.imports,
        },
    ))
}

#[salsa::tracked]
fn mir_query(db: &dyn Db, source: SourceProgram) -> Arc<MirPipelineResult> {
    let graph = program_graph_query(db, source);
    let mir = mir_lowering::lower_program(db, source);
    let mut mir = match mir {
        Ok(mir) => mir,
        Err(error) => {
            let message = error.to_string();
            let ysa_mir::MirLowerError {
                source_path, span, ..
            } = error;
            let source_path = source_path.unwrap_or_else(|| source.path(db));
            return Arc::new(MirPipelineResult {
                mir: None,
                diagnostic: Some(
                    Diagnostic::invalid_mir(message, span).with_source_path(source_path),
                ),
            });
        }
    };
    if let Err(diagnostic) = mir_source::resolve_sources(db, &graph, &mut mir) {
        return Arc::new(MirPipelineResult {
            mir: None,
            diagnostic: Some(*diagnostic),
        });
    }
    Arc::new(match optimize(mir) {
        Ok(mir) => MirPipelineResult {
            mir: Some(Arc::new(mir)),
            diagnostic: None,
        },
        Err(error) => {
            let message = error.to_string();
            let ysa_midend::MirOptimizationError {
                source_path, span, ..
            } = error;
            let source_path = source_path.unwrap_or_else(|| source.path(db));
            MirPipelineResult {
                mir: None,
                diagnostic: Some(
                    Diagnostic::invalid_mir(message, span).with_source_path(source_path),
                ),
            }
        }
    })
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
        let source_path = module.source.path(db);
        diagnostics.extend(
            module
                .typed
                .diagnostics
                .iter()
                .cloned()
                .map(|diagnostic| diagnostic_source_path(diagnostic, &source_path)),
        );
    }
    diagnostics.extend(validate_reference_safety(
        graph.modules.iter().map(|module| &module.typed.module),
    ));
    // MIR lowering requires a well-typed program; lowering after a semantic error
    // only repeats it as an internal lowering failure.
    let semantically_valid = diagnostics
        .iter()
        .all(|diagnostic| diagnostic.severity != ysa_diagnostics::Severity::Error);
    if semantically_valid && let Some(diagnostic) = mir_query(db, source).diagnostic.clone() {
        diagnostics.push(diagnostic);
    }
    Arc::new(dedup_diagnostics(diagnostics))
}

#[salsa::tracked]
fn diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    let typed = typed_module_query(db, source);
    diagnostics.extend_from_slice(&typed.diagnostics);
    let source_path = source.path(db);
    Arc::new(dedup_diagnostics(
        diagnostics
            .into_iter()
            .map(|diagnostic| diagnostic_source_path(diagnostic, &source_path))
            .collect(),
    ))
}

#[salsa::tracked]
fn full_diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    let typed = typed_module_query(db, source);
    diagnostics.extend_from_slice(&typed.diagnostics);
    let graph = program_graph_query(db, source);
    let root_path = source.path(db);
    for diagnostic in &mut diagnostics {
        if diagnostic.source_path.is_none() {
            diagnostic.source_path = Some(root_path.clone());
        }
    }
    for module in &graph.modules {
        let source_path = module.source.path(db);
        diagnostics.extend(
            module
                .typed
                .diagnostics
                .iter()
                .cloned()
                .map(|diagnostic| diagnostic_source_path(diagnostic, &source_path)),
        );
    }
    diagnostics.extend(validate_reference_safety(
        graph.modules.iter().map(|module| &module.typed.module),
    ));
    diagnostics.extend(duplicate_native_export_diagnostics(db, &graph));
    Arc::new(dedup_diagnostics(diagnostics))
}

fn dedup_diagnostics(mut diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diagnostics.sort_by_key(|diagnostic| {
        (
            diagnostic.span.map_or(usize::MAX, |span| span.start),
            diagnostic.source_path.clone(),
            diagnostic.message.clone(),
        )
    });
    diagnostics.dedup_by(|left, right| {
        left.severity == right.severity
            && left.message == right.message
            && left.span == right.span
            && left.source_path == right.source_path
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
    head: &ProcHead,
) -> Option<&'a ysa_syntax::ProcSyntax> {
    if let Some(generated) = elaborated
        .generated_decls
        .iter()
        .find(|decl| decl.head.decl_id() == head.decl_id)
        .and_then(|decl| match &decl.syntax {
            Some(GeneratedDeclSyntax::Proc(syntax)) => Some(syntax),
            Some(GeneratedDeclSyntax::Const(_)) | None => None,
        })
    {
        return Some(generated);
    }
    let mut proc_position = 0;
    for source_head in &elaborated.source_heads {
        if source_head.decl_id() == head.decl_id {
            return nth_proc_syntax(&module.items, &mut proc_position);
        }
        if matches!(source_head, DeclHead::Proc(_)) {
            proc_position += 1;
        }
    }
    None
}

fn collect_import_paths(db: &dyn Db, source: SourceProgram) -> Vec<String> {
    let current_path = source.path(db);
    let mut collector = ImportPathCollector {
        roots: db.module_roots(),
        current_path: &current_path,
        imports: Vec::new(),
    };
    collector.visit_module(&parse_query(db, source).module);
    let mut imports = collector.imports;
    imports.sort();
    imports.dedup();
    imports
}

fn imported_source_programs(db: &dyn Db, source: SourceProgram) -> Vec<SourceProgram> {
    let catalog = db.source_catalog();
    let _ = catalog.generation(db);
    collect_import_paths(db, source)
        .into_iter()
        .filter_map(|import_path| db.source_by_path(&import_path))
        .collect()
}

fn imported_source_programs_recursive(db: &dyn Db, source: SourceProgram) -> Vec<SourceProgram> {
    let mut visited = HashSet::new();
    visited.insert(source);
    let mut ordered = Vec::new();
    collect_imported_source_programs_recursive(db, source, &mut visited, &mut ordered);
    ordered
}

fn collect_imported_source_programs_recursive(
    db: &dyn Db,
    source: SourceProgram,
    visited: &mut HashSet<SourceProgram>,
    ordered: &mut Vec<SourceProgram>,
) {
    for import_source in imported_source_programs(db, source) {
        if !visited.insert(import_source) {
            continue;
        }
        ordered.push(import_source);
        collect_imported_source_programs_recursive(db, import_source, visited, ordered);
    }
}

struct ImportPathCollector<'a> {
    roots: &'a ModuleRoots,
    current_path: &'a str,
    imports: Vec<String>,
}

impl<'a> SyntaxVisitor<'a> for ImportPathCollector<'_> {
    fn visit_expr(&mut self, expr: &'a ysa_syntax::ExprSyntax) {
        if let ysa_syntax::ExprSyntax::Call(callee, _, _) = expr
            && let ysa_syntax::ExprSyntax::Builtin(builtin) = callee.as_ref()
            && builtin.kind == ysa_syntax::BuiltinKind::CreateGc
        {
            self.imports.push(builtin_module_path().to_string());
        }
        if let ysa_syntax::ExprSyntax::Call(callee, args, _) = expr
            && let ysa_syntax::ExprSyntax::Builtin(builtin) = callee.as_ref()
            && builtin.kind == ysa_syntax::BuiltinKind::Import
            && let [ysa_syntax::ExprSyntax::String(path, _)] = args.as_slice()
        {
            let module_path = match path.as_str() {
                "std" => Some(standard_library_source_path().to_owned()),
                "builtin" => Some(builtin_module_path().to_owned()),
                package if ysa_sema::is_package_import_name(package) => {
                    self.roots.package_module_path(package)
                }
                relative if ysa_sema::is_relative_import(relative) => self
                    .roots
                    .relative_import_module_path(self.current_path, relative),
                _ => None,
            };
            self.imports.extend(module_path);
        }
        syntax_visit::walk_expr(self, expr);
    }
}

fn nth_proc_syntax<'a>(
    items: &'a [ysa_syntax::ItemSyntax],
    remaining: &mut u32,
) -> Option<&'a ysa_syntax::ProcSyntax> {
    for item in items {
        match item {
            ysa_syntax::ItemSyntax::Public { item, .. } => {
                if let Some(proc) = nth_proc_syntax(std::slice::from_ref(item.as_ref()), remaining)
                {
                    return Some(proc);
                }
            }
            ysa_syntax::ItemSyntax::Directive(_)
            | ysa_syntax::ItemSyntax::Test(_)
            | ysa_syntax::ItemSyntax::Const(_)
            | ysa_syntax::ItemSyntax::Tag(_)
            | ysa_syntax::ItemSyntax::Flags(_)
            | ysa_syntax::ItemSyntax::Error(_)
            | ysa_syntax::ItemSyntax::Protocol(_)
            | ysa_syntax::ItemSyntax::Opaque(_)
            | ysa_syntax::ItemSyntax::Union(_) => {}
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
        }
    }
    None
}

#[salsa::db]
pub(crate) trait Db: salsa::Database {
    fn source_by_path(&self, path: &str) -> Option<SourceProgram>;
    fn source_id_by_path(&self, path: &str) -> Option<SourceId>;
    fn source_catalog(&self) -> SourceCatalog;
    /// Roots that name source files; reading them inside a query tracks them.
    fn module_roots(&self) -> &Arc<ModuleRoots>;
}

#[salsa::db]
/// Database representation of `Database`.
pub struct Database {
    storage: salsa::Storage<Self>,
    source_catalog_generation: u32,
    source_catalog: Option<SourceCatalog>,
    source_programs: SourcePrograms,
    target: Option<Target>,
    runtime: BuiltinRuntime,
}

impl Default for Database {
    fn default() -> Self {
        let mut db = Self {
            storage: salsa::Storage::default(),
            source_catalog_generation: 0,
            source_catalog: None,
            source_programs: SourcePrograms::default(),
            target: None,
            runtime: BuiltinRuntime::default(),
        };
        db.source_catalog = Some(SourceCatalog::new(
            &db,
            db.source_catalog_generation,
            Arc::new(ModuleRoots::new(StdRoot::locate())),
        ));
        db
    }
}

#[salsa::db]
impl salsa::Database for Database {}

#[salsa::db]
impl Db for Database {
    fn source_by_path(&self, path: &str) -> Option<SourceProgram> {
        let source_id = self.source_programs.id_for_path(path)?;
        self.source_programs.get(source_id)
    }

    fn source_id_by_path(&self, path: &str) -> Option<SourceId> {
        self.source_programs.id_for_path(path)
    }

    fn source_catalog(&self) -> SourceCatalog {
        self.source_catalog
            .unwrap_or_else(|| panic!("source catalog is not initialized"))
    }

    fn module_roots(&self) -> &Arc<ModuleRoots> {
        self.source_catalog().module_roots(self)
    }
}

impl Database {
    /// Performs the database `new` operation.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Performs the database `from_source` operation.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the standard library source graph cannot be loaded.
    pub fn from_source(
        path: impl Into<String>,
        text: impl Into<String>,
    ) -> io::Result<(Self, SourceId)> {
        let mut db = Self::new();
        let target = Target::host()
            .ok_or_else(|| io::Error::other("YSA does not support the current host target"))?;
        db.set_target(target);
        db.load_standard_library_sources()?;
        let source_id = db.insert_source(path, text);
        Ok((db, source_id))
    }

    /// Performs the database `set_target` operation.
    pub fn set_target(&mut self, target: Target) {
        self.target = Some(target);
        let source = builtin_module_source_for_runtime(target, self.runtime);
        if let Some(source_id) = self.source_id_for_path(builtin_module_path()) {
            self.update_source(source_id, source);
        } else {
            self.insert_source(builtin_module_path(), source);
        }
    }

    /// Selects the runtime represented by the compiler-generated builtin module.
    pub fn set_runtime(&mut self, runtime: BuiltinRuntime) {
        self.runtime = runtime;
        if let Some(target) = self.target {
            let source = builtin_module_source_for_runtime(target, runtime);
            if let Some(source_id) = self.source_id_for_path(builtin_module_path()) {
                self.update_source(source_id, source);
            } else {
                self.insert_source(builtin_module_path(), source);
            }
        }
    }

    /// Performs the database `insert_source` operation.
    pub fn insert_source(&mut self, path: impl Into<String>, text: impl Into<String>) -> SourceId {
        let path = path.into();
        let input = SourceInput::new(
            self,
            path.clone(),
            path.clone(),
            text.into(),
            BuildChecks::default(),
            None,
        );
        let source = SourceProgram::new(self, input, None);
        let source_id = self.source_programs.insert(path, source);
        self.bump_source_catalog();
        source_id
    }

    /// Performs the database `update_source` operation.
    pub fn update_source(&mut self, source_id: SourceId, text: impl Into<String>) {
        let input = self.lookup_source(source_id).input(self);
        input.set_text(self).to(text.into());
    }

    /// Performs the database `source` operation.
    pub fn source(&self, source_id: SourceId) -> SourceFile {
        let source = self.lookup_source(source_id);
        SourceFile::new(source.path(self), source.text(self))
    }

    /// Performs the database `source_id_for_path` operation.
    pub fn source_id_for_path(&self, path: &str) -> Option<SourceId> {
        self.source_programs.id_for_path(path)
    }

    /// Performs the database `all_source_ids` operation.
    pub fn all_source_ids(&self) -> Vec<SourceId> {
        self.source_programs.ids().collect()
    }

    /// Performs the database `parse` operation.
    pub fn parse(&self, source_id: SourceId) -> QueryResult<ModuleSyntax> {
        let source = self.lookup_source(source_id);
        let parsed = parse_query(self, source);
        QueryResult {
            value: Arc::clone(&parsed.module),
            diagnostics: parsed.diagnostics.clone(),
        }
    }

    /// Performs the database `declared_module` operation.
    pub fn declared_module(&self, source_id: SourceId) -> QueryResult<DeclaredModule> {
        let source = self.lookup_source(source_id);
        let declared = declared_module_query(self, source);
        QueryResult {
            value: declared,
            diagnostics: parse_query(self, source).diagnostics.clone(),
        }
    }

    /// Performs the database `elaborated_module` operation.
    pub fn elaborated_module(&self, source_id: SourceId) -> QueryResult<ElaborationResult> {
        let source = self.lookup_source(source_id);
        let elaborated = elaborated_module_query(self, source);
        let parsed = parse_query(self, source);
        let requests = registration_requests_query(self, source);
        QueryResult {
            value: Arc::clone(&elaborated),
            diagnostics: merged_diagnostics([
                parsed.diagnostics.as_slice(),
                requests.diagnostics.as_slice(),
                elaborated.diagnostics.as_slice(),
            ]),
        }
    }

    /// Performs the database `typed_module` operation.
    pub fn typed_module(&self, source_id: SourceId) -> QueryResult<TypedModule> {
        let source = self.lookup_source(source_id);
        let typed = typed_module_query(self, source);
        QueryResult {
            value: typed,
            diagnostics: self.diagnostics(source_id),
        }
    }

    /// Performs the database `full_typed_module` operation.
    pub fn full_typed_module(&self, source_id: SourceId) -> QueryResult<TypedModule> {
        let source = self.lookup_source(source_id);
        let typed = final_typed_module_query(self, source);
        QueryResult {
            value: typed,
            diagnostics: (*full_diagnostics_query(self, source)).clone(),
        }
    }

    /// Performs the database `registration_requests` operation.
    pub fn registration_requests(
        &self,
        source_id: SourceId,
    ) -> QueryResult<RequestCollectionResult> {
        let source = self.lookup_source(source_id);
        let requests = registration_requests_query(self, source);
        let parsed = parse_query(self, source);
        QueryResult {
            value: Arc::clone(&requests),
            diagnostics: merged_diagnostics([
                parsed.diagnostics.as_slice(),
                requests.diagnostics.as_slice(),
            ]),
        }
    }

    /// Performs the database `mir` operation.
    pub fn mir(&self, source_id: SourceId) -> MirQueryResult {
        let source = self.lookup_source(source_id);
        let pipeline = mir_query(self, source);
        MirQueryResult {
            value: pipeline.mir.as_ref().map(Arc::clone),
            diagnostics: self.mir_diagnostics(source_id),
        }
    }

    /// Performs the database `mir_diagnostics` operation.
    pub fn mir_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        let mut diagnostics = mir_diagnostics_query(self, source).as_ref().clone();
        diagnostics.extend(
            assertion_checks::diagnostics_query(self, source)
                .iter()
                .cloned(),
        );
        diagnostics.extend(self.native_abi_diagnostics(source));
        diagnostics.extend(self.check_diagnostics(source_id));
        dedup_diagnostics(diagnostics)
    }

    /// The C ABI errors of the program rooted at `source` on the selected
    /// target. A database without a target has no C ABI to check against.
    fn native_abi_diagnostics(&self, source: SourceProgram) -> Vec<Diagnostic> {
        self.target
            .map(|target| native_abi_checks::diagnostics(self, source, target))
            .unwrap_or_default()
    }

    /// Performs the database `located_mir_diagnostics` operation.
    pub fn located_mir_diagnostics(&self, source_id: SourceId) -> Vec<LocatedDiagnostic> {
        self.locate_diagnostics(source_id, self.mir_diagnostics(source_id))
    }

    /// Performs the database `diagnostics` operation.
    pub fn diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        (*diagnostics_query(self, source)).clone()
    }

    /// Performs the database `located_diagnostics` operation.
    pub fn located_diagnostics(&self, source_id: SourceId) -> Vec<LocatedDiagnostic> {
        self.locate_diagnostics(source_id, self.diagnostics(source_id))
    }

    /// Performs the database `full_diagnostics` operation.
    pub fn full_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let mut diagnostics = self.unit_semantic_diagnostics(self.lookup_source(source_id));
        diagnostics.extend(self.check_diagnostics(source_id));
        dedup_diagnostics(diagnostics)
    }

    /// Every semantic diagnostic of one compilation unit and the modules it imports.
    fn unit_semantic_diagnostics(&self, source: SourceProgram) -> Vec<Diagnostic> {
        let mut diagnostics = (*full_diagnostics_query(self, source)).clone();
        diagnostics.extend(
            assertion_checks::diagnostics_query(self, source)
                .iter()
                .cloned(),
        );
        diagnostics.extend(self.native_abi_diagnostics(source));
        diagnostics
    }

    /// Performs the database `located_full_diagnostics` operation.
    pub fn located_full_diagnostics(&self, source_id: SourceId) -> Vec<LocatedDiagnostic> {
        self.locate_diagnostics(source_id, self.full_diagnostics(source_id))
    }

    fn locate_diagnostics(
        &self,
        fallback_source_id: SourceId,
        diagnostics: Vec<Diagnostic>,
    ) -> Vec<LocatedDiagnostic> {
        diagnostics
            .into_iter()
            .map(|diagnostic| {
                let source = diagnostic
                    .source_path
                    .as_deref()
                    .and_then(|path| self.source_id_for_origin(path))
                    .map_or_else(
                        || self.source(fallback_source_id),
                        |source_id| self.source(source_id),
                    );
                locate_diagnostic(diagnostic, &source)
            })
            .collect()
    }

    /// Performs the database `proc_expr_facts` operation.
    pub fn proc_expr_facts(&self, source_id: SourceId, proc_index: u32) -> Vec<ExprFact> {
        let source = self.lookup_source(source_id);
        (*proc_expr_facts_query(self, source, proc_index)).clone()
    }

    /// Performs the database `comptime_value` operation.
    pub fn comptime_value(
        &self,
        source_id: SourceId,
        proc_index: u32,
        expr_id: u32,
    ) -> Option<Value> {
        let source = self.lookup_source(source_id);
        (*comptime_value_query(self, source, proc_index, expr_id)).clone()
    }

    /// Returns the roots that name every source file of this database.
    #[must_use]
    pub fn module_roots(&self) -> &Arc<ModuleRoots> {
        Db::module_roots(self)
    }

    /// Names source files through `roots`. Sources loaded under a standard-library
    /// or package identity that `roots` no longer gives their file are forgotten,
    /// so the next load names them anew.
    pub fn set_module_roots(&mut self, roots: ModuleRoots) {
        if **self.module_roots() == roots {
            return;
        }
        let stale = self
            .all_source_ids()
            .into_iter()
            .filter(|source_id| {
                let source = self.lookup_source(*source_id);
                let path = source.path(self);
                (ysa_sema::is_standard_library_module(&path)
                    || ysa_sema::package_alias(&path).is_some())
                    && roots.module_path_for_file(&source.origin_path(self)) != path
            })
            .collect::<Vec<_>>();
        for source_id in stale {
            self.source_programs.forget(source_id);
        }
        let source_catalog = Db::source_catalog(self);
        source_catalog.set_module_roots(self).to(Arc::new(roots));
        self.bump_source_catalog();
    }

    fn bump_source_catalog(&mut self) {
        self.source_catalog_generation += 1;
        let generation = self.source_catalog_generation;
        let Some(source_catalog) = self.source_catalog else {
            return;
        };
        source_catalog.set_generation(self).to(generation);
    }
}

#[cfg(test)]
mod tests;
