//! Incremental compiler database and IDE query APIs.
use std::{collections::HashSet, fs, io, sync::Arc};

mod completion_context;
mod completions;
mod ide;
mod ide_queries;
mod module_registry;
mod program_graph;
mod source;

use completion_context::{
    builtin_prefix_at, collect_local_completions_from_block, completion_struct_table,
    expected_type_for_inferred_member, identifier_prefix_at, inferred_member_prefix_at,
    member_completion_context, tag_variant_completions,
};
use completions::builtin_completions;
pub use ide::{
    CodeAction, CompletionItem, DefinitionLocation, HoverInfo, InlayHint, LineColumn,
    LocatedDiagnostic, LspWorkspace, SemanticToken, SemanticTokenKind, SignatureHelp, SourceRange,
};
use ide::{display_type, display_value, locate_diagnostic};
use module_registry::imported_module_registry_query;
use program_graph::{duplicate_native_export_diagnostics, program_graph_query};
use salsa::Setter;
pub use source::{QueryResult, SourceId};
use source::{SourceCatalog, SourceProgram, SourcePrograms};
use ysa_diagnostics::{Diagnostic, ProcSyntaxAction, SourceFile, Span};
use ysa_midend::optimize;
use ysa_mir::{MirModule, lower_to_mir_with_imports};
use ysa_sema::{
    BuiltinRuntime, CanonicalPath, ComptimeModuleInput, Decl, DeclHead, DeclaredModule,
    ElaboratedModule, ElaborationResult, Expr, ExprFact, GeneratedDeclSyntax, ModuleId, ModuleKey,
    ModuleRegistry, ParamMode, ProcBodyAnalysisContext, ProcBodyResult, ProcHead,
    RequestCollectionResult, Type, TypeReference, TypedModule, Value, analyze_proc_body,
    analyze_proc_body_with_context, build_declared_module, builtin_module_path,
    builtin_module_source_for_runtime, collect_registration_requests_with_modules,
    collect_struct_table_from_heads, collect_type_references_with_heads,
    elaborate_declared_module_with_requests, elaborated_heads, extend_struct_table_from_decls,
    package_source_path, source_module_decl_table, standard_library_source_path,
    struct_table_from_decls_with_imports, syntax_visit, typecheck_elaborated_module,
    typecheck_elaborated_module_headers, validate_reference_safety, validate_semantic_module,
};
use ysa_sema::{sema_visit::SemaVisitor, syntax_visit::SyntaxVisitor};
use ysa_syntax::{ModuleSyntax, ParseResult, parse};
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
    mir: Option<MirModule>,
    diagnostic: Option<Diagnostic>,
}

fn query_index(index: usize, context: &str) -> u32 {
    u32::try_from(index)
        .unwrap_or_else(|_| panic!("{context} exceeds the supported u32 query index space"))
}

#[salsa::tracked]
fn parse_query(db: &dyn Db, source: SourceProgram) -> Arc<ParseResult> {
    Arc::new(parse(&source.text(db)))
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
    ))
}

#[salsa::tracked]
fn elaborated_module_query(db: &dyn Db, source: SourceProgram) -> Arc<ElaborationResult> {
    let declared = declared_module_query(db, source);
    let requests = registration_requests_query(db, source);
    Arc::new(elaborate_declared_module_with_requests(
        &declared,
        requests.requests.iter().cloned(),
    ))
}

#[salsa::tracked]
fn proc_body_query(db: &dyn Db, source: SourceProgram, proc_index: u32) -> Arc<ProcBodyResult> {
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let typed = typed_module_query(db, source);
    let decl_table = source_module_decl_table(&typed.module);
    let module_registry = imported_module_registry_query(db, source);
    let mut imported_structs = ysa_sema::StructTable::default();
    imported_structs.extend_from_module_registry(&module_registry);
    let mut struct_table =
        struct_table_from_decls_with_imports(typed.module.decls.iter(), &imported_structs);
    struct_table.extend_from(&imported_structs);
    let Some(head) = typed
        .module
        .decls
        .get(proc_index as usize)
        .and_then(|decl| match decl {
            Decl::Proc(proc) => Some(ProcHead::from(proc.as_ref())),
            Decl::Const(_) | Decl::Protocol(_) | Decl::Struct(_) => None,
        })
    else {
        return Arc::new(missing_proc_body_result(
            proc_index,
            None,
            Diagnostic::expected_proc_head_at_index(proc_index, None),
        ));
    };
    let Some(proc_syntax) = proc_syntax_for_head(&parsed.module, &elaborated.module, &head) else {
        return Arc::new(empty_proc_body_for_head(
            &head,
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
                &head,
                ysa_sema::Block {
                    statements: Vec::new(),
                },
            ),
            expr_facts: Vec::new(),
            specialization_uses: Vec::new(),
            diagnostics: Vec::new(),
        });
    }
    let heads = typed.module.decl_heads();
    Arc::new(analyze_proc_body(
        proc_syntax,
        &head,
        &struct_table,
        &decl_table,
        &heads,
        typed.module.module_id,
        &module_registry,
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
        generated_decls
            .iter()
            .filter(|decl| decl.owner == location.source)
            .map(|decl| &decl.decl),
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
    let body = std::mem::replace(
        &mut analyzed.proc.body,
        ysa_sema::Block {
            statements: Vec::new(),
        },
    );
    analyzed.proc = ysa_sema::ProcDecl::from_head_with_body(&emitted_head, body);
    Arc::new(analyzed)
}

fn empty_proc_body_for_head(head: &ProcHead, diagnostic: Diagnostic) -> ProcBodyResult {
    ProcBodyResult {
        proc: ysa_sema::ProcDecl::from_head_with_body(
            head,
            ysa_sema::Block {
                statements: Vec::new(),
            },
        ),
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
        ),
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
fn mir_query(db: &dyn Db, source: SourceProgram) -> Arc<MirPipelineResult> {
    let graph = program_graph_query(db, source);
    let root_module = graph.modules.iter().find(|module| module.source == source);
    let Some(root_module) = root_module else {
        let source_path = source.path(db);
        return Arc::new(MirPipelineResult {
            mir: None,
            diagnostic: Some(
                Diagnostic::invalid_mir(
                    format!("program graph does not contain its root source `{source_path}`"),
                    None,
                )
                .with_source_path(source_path),
            ),
        });
    };
    let typed_module = &root_module.typed.module;
    let mir = lower_to_mir_with_imports(
        typed_module,
        graph
            .modules
            .iter()
            .filter(move |module| module.source != source)
            .map(|module| &module.typed.module),
    );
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
    mir.line_starts = compute_line_starts(&source.text(db));
    Arc::new(match optimize(mir) {
        Ok(mir) => MirPipelineResult {
            mir: Some(mir),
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
                .map(|diagnostic| diagnostic.with_source_path(source_path.clone())),
        );
    }
    diagnostics.extend(validate_reference_safety(
        graph.modules.iter().map(|module| &module.typed.module),
    ));
    if let Some(diagnostic) = mir_query(db, source).diagnostic.clone() {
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
            .map(|diagnostic| diagnostic.with_source_path(source_path.clone()))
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
                .map(|diagnostic| diagnostic.with_source_path(source_path.clone())),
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
    current_path: &'a str,
    imports: Vec<String>,
}

impl<'a> SyntaxVisitor<'a> for ImportPathCollector<'_> {
    fn visit_expr(&mut self, expr: &'a ysa_syntax::ExprSyntax) {
        if let ysa_syntax::ExprSyntax::Call(callee, args) = expr
            && let ysa_syntax::ExprSyntax::Builtin(builtin) = callee.as_ref()
            && builtin.kind == ysa_syntax::BuiltinKind::Import
            && let [ysa_syntax::ExprSyntax::String(path, _)] = args.as_slice()
        {
            if path == "std" {
                self.imports.push(standard_library_source_path());
            } else if path == "builtin" {
                self.imports.push(builtin_module_path().to_string());
            } else if is_package_import_name(path) {
                self.imports.push(package_source_path(path));
            } else if path.starts_with('.')
                && std::path::Path::new(path.as_str())
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("ysa"))
            {
                self.imports
                    .push(normalize_relative_import_path(self.current_path, path));
            }
        }
        syntax_visit::walk_expr(self, expr);
    }
}

fn is_package_import_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
        && chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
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
    fn source_by_path(&self, path: &str) -> Option<SourceProgram>;
    fn source_id_by_path(&self, path: &str) -> Option<SourceId>;
    fn source_catalog(&self) -> SourceCatalog;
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
        db.source_catalog = Some(SourceCatalog::new(&db, db.source_catalog_generation));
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
        let source = SourceProgram::new(self, path.clone(), text.into());
        let source_id = self.source_programs.insert(path, source);
        self.bump_source_catalog();
        source_id
    }

    /// Performs the database `update_source` operation.
    pub fn update_source(&mut self, source_id: SourceId, text: impl Into<String>) {
        let source = self.lookup_source(source_id);
        source.set_text(self).to(text.into());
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
            value: Arc::new(parsed.module.clone()),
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
            value: pipeline.mir.clone().map(Arc::new),
            diagnostics: mir_diagnostics_query(self, source).as_ref().clone(),
        }
    }

    /// Performs the database `mir_diagnostics` operation.
    pub fn mir_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        mir_diagnostics_query(self, source).as_ref().clone()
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
        let source = self.lookup_source(source_id);
        (*full_diagnostics_query(self, source)).clone()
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
                    .and_then(|path| self.source_id_for_path(path))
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

    fn load_standard_library_sources(&mut self) -> io::Result<()> {
        let std_path = standard_library_source_path();
        self.load_source_tree_from_disk(&std_path)
    }

    fn load_source_tree_from_disk(&mut self, path: &str) -> io::Result<()> {
        if self.source_id_for_path(path).is_some() {
            return Ok(());
        }
        let text = if path == builtin_module_path() {
            let target = self.target.ok_or_else(|| {
                io::Error::other("the builtin module requires an explicit compilation target")
            })?;
            builtin_module_source_for_runtime(target, self.runtime)
        } else {
            fs::read_to_string(path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("failed to read source `{path}`: {error}"),
                )
            })?
        };
        let source_id = self.insert_source(path.to_string(), text.clone());
        for import in collect_import_paths(self, self.lookup_source(source_id)) {
            if self.source_id_for_path(&import).is_none() {
                self.load_source_tree_from_disk(&import)?;
            }
        }
        Ok(())
    }

    fn load_source_imports_from_disk(&mut self, source_id: SourceId) -> io::Result<()> {
        let source = self.lookup_source(source_id);
        for import in collect_import_paths(self, source) {
            if !import.starts_with("package:") && self.source_id_for_path(&import).is_none() {
                self.load_source_tree_from_disk(&import)?;
            }
        }
        Ok(())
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
