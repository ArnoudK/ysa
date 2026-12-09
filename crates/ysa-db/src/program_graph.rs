use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, ProcSyntaxAction};
use ysa_sema::sema_visit::{
    SemaFolder, SemaVisitor, walk_expr, walk_expr_mut, walk_place_mut, walk_stmt_mut,
};
use ysa_sema::{
    AggregateType, CanonicalPath, ComptimeModuleInput, ContainerId, Decl, DeclId,
    ElaborationResult, GeneratedDeclSyntax, RegistrationRequest, SemanticModule, TypedModule,
    Value, collect_registration_requests_for_proc_with_modules,
    elaborate_declared_module_with_requests, resolve_proc_head_syntax_types,
    specialization_registration_request, substitute_type_args,
};

use super::{
    Db, SourceProgram, dedup_diagnostics, elaborated_heads, elaborated_module_query,
    empty_proc_body_for_head, generated_proc_body, imported_source_programs_recursive,
    proc_body_query, proc_syntax_for_head, typed_module_query,
};

#[derive(PartialEq, Eq)]
pub(crate) struct ReachableTypedModule {
    pub(crate) source: SourceProgram,
    pub(crate) typed: Arc<TypedModule>,
}

#[derive(PartialEq, Eq)]
pub(crate) struct ProgramGraph {
    pub(crate) procedure_sources: HashMap<CanonicalPath, SourceProgram>,
    pub(crate) modules: Vec<ReachableTypedModule>,
    pub(crate) reified_specializations: Vec<ReifiedSpecialization>,
    pub(crate) reified_generated_decls: Vec<ReifiedGeneratedDecl>,
}

pub(crate) fn duplicate_native_export_diagnostics(
    db: &dyn Db,
    graph: &ProgramGraph,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut native_exports = HashMap::<String, String>::new();
    for module in &graph.modules {
        let source_path = module.source.path(db);
        for export in &module.typed.module.exports {
            for (symbol, span) in std::iter::once((&export.symbol, export.span)).chain(
                export
                    .aliases
                    .iter()
                    .map(|alias| (&alias.symbol, alias.span)),
            ) {
                if let Some(first_path) = native_exports.get(symbol) {
                    diagnostics.push(
                        Diagnostic::invalid_export(
                            format!(
                                "native export symbol `{symbol}` is also declared in `{first_path}`"
                            ),
                            Some(span),
                        )
                        .with_source_path(source_path.clone()),
                    );
                } else {
                    native_exports.insert(symbol.clone(), source_path.clone());
                }
            }
        }
    }
    diagnostics
}

#[derive(PartialEq, Eq)]
pub(crate) struct ReifiedSpecialization {
    pub(crate) source: CanonicalPath,
    pub(crate) instantiated: CanonicalPath,
    pub(crate) owner: SourceProgram,
    pub(crate) decl_id: ysa_sema::DeclId,
    pub(crate) call_span: ysa_diagnostics::Span,
}

#[derive(PartialEq, Eq)]
pub(crate) struct ReifiedGeneratedDecl {
    pub(crate) owner: SourceProgram,
    pub(crate) decl: Decl,
}

pub(crate) struct ProcLocation<'a> {
    pub(crate) source: SourceProgram,
    pub(crate) decl_index: usize,
    pub(crate) head: ysa_sema::ProcHead,
    pub(crate) analysis_head: Option<ysa_sema::ProcHead>,
    pub(crate) generated_syntax: Option<GeneratedProcSyntax<'a>>,
    pub(crate) origin_source: Option<SourceProgram>,
    pub(crate) origin_container: Option<ContainerId>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ProcKey {
    source: SourceProgram,
    decl_id: DeclId,
    instantiation: Option<Arc<str>>,
}

impl ProcKey {
    fn source_proc(source: SourceProgram, decl_id: DeclId) -> Self {
        Self {
            source,
            decl_id,
            instantiation: None,
        }
    }

    fn instantiated(
        source: SourceProgram,
        decl_id: DeclId,
        instantiation: Option<Arc<str>>,
    ) -> Self {
        Self {
            source,
            decl_id,
            instantiation,
        }
    }
}

pub(crate) enum GeneratedProcSyntax<'a> {
    Borrowed(&'a ysa_syntax::ProcSyntax),
    Owned(Arc<ysa_syntax::ProcSyntax>),
}

impl GeneratedProcSyntax<'_> {
    fn as_ref(&self) -> &ysa_syntax::ProcSyntax {
        match self {
            Self::Borrowed(syntax) => syntax,
            Self::Owned(syntax) => syntax,
        }
    }
}

impl ProcLocation<'_> {
    pub(crate) fn analysis_head(&self) -> &ysa_sema::ProcHead {
        self.analysis_head.as_ref().unwrap_or(&self.head)
    }
}

#[derive(Default)]
struct ProcLocations<'a> {
    entries: HashMap<ProcKey, ProcLocation<'a>>,
}

impl<'a> ProcLocations<'a> {
    fn insert(&mut self, key: ProcKey, location: ProcLocation<'a>) {
        self.entries.insert(key, location);
    }

    fn contains(&self, key: &ProcKey) -> bool {
        self.entries.contains_key(key)
    }

    fn get(&self, key: &ProcKey) -> Option<&ProcLocation<'a>> {
        self.entries.get(key).or_else(|| {
            key.instantiation.as_ref().and_then(|_| {
                self.entries
                    .get(&ProcKey::source_proc(key.source, key.decl_id))
            })
        })
    }

    fn enqueue_entry_points(
        &self,
        root: SourceProgram,
        entry: Option<DeclId>,
        headers: &ProgramHeaders,
        queue: &mut VecDeque<ProcKey>,
    ) {
        if let Some(entry) = entry {
            queue.push_back(ProcKey::source_proc(root, entry));
            return;
        }
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, location)| location.source == root && location.head.name == "main")
            .collect();
        entries.sort_by(|(_, left), (_, right)| {
            left.head.canonical_path.cmp(&right.head.canonical_path)
        });
        queue.extend(entries.into_iter().map(|(key, _)| key.clone()));
        for (source, typed) in headers {
            queue.extend(
                typed
                    .module
                    .exports
                    .iter()
                    .map(|export| ProcKey::source_proc(*source, export.decl_id)),
            );
        }
    }

    fn enqueue_if_known(&self, key: ProcKey, queue: &mut VecDeque<ProcKey>) {
        if self.get(&key).is_some() {
            queue.push_back(key);
        }
    }
}

#[derive(Default)]
struct SourceProgramsByModuleId {
    entries: Vec<Option<SourceProgram>>,
}

type ProgramHeaders = Vec<(SourceProgram, Arc<TypedModule>)>;
type ElaboratedModules = HashMap<SourceProgram, Arc<ElaborationResult>>;

impl SourceProgramsByModuleId {
    fn insert(&mut self, module_id: ysa_sema::ModuleId, source: SourceProgram) {
        let index = module_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        assert!(
            self.entries[index].replace(source).is_none(),
            "program graph invariant violation: duplicate source program for module id {module_id:?}"
        );
    }

    fn get(&self, module_id: ysa_sema::ModuleId) -> Option<SourceProgram> {
        self.entries.get(module_id.0 as usize).copied().flatten()
    }
}

#[salsa::tracked]
pub(crate) fn program_graph_query(db: &dyn Db, root: SourceProgram) -> Arc<ProgramGraph> {
    let graph = build_program_graph(db, root, None);
    Arc::new(graph)
}

pub(crate) fn build_program_graph(
    db: &dyn Db,
    root: SourceProgram,
    entry: Option<DeclId>,
) -> ProgramGraph {
    let (headers, elaborated_modules) = collect_program_modules(db, root);
    let mut source_by_module_id = SourceProgramsByModuleId::default();
    let mut program_registry =
        ysa_sema::ModuleRegistry::new(std::sync::Arc::clone(db.module_roots()));
    for (source, typed) in &headers {
        source_by_module_id.insert(typed.module.module_id, *source);
        program_registry.insert_shared(super::module_registry::source_module_info_query(
            db, *source,
        ));
    }
    let mut proc_locations = collect_proc_locations(
        &headers,
        &elaborated_modules,
        &source_by_module_id,
        entry.is_some(),
    );
    let mut next_specialization_decl_ids = next_specialization_decl_ids(&headers);

    let mut queue = VecDeque::new();
    proc_locations.enqueue_entry_points(root, entry, &headers, &mut queue);

    let mut reachable = HashSet::new();
    let mut bodies = HashMap::new();
    let mut body_diagnostics = HashMap::<SourceProgram, Vec<Diagnostic>>::new();
    let mut reified_specializations = Vec::new();
    let mut reified_generated_decls = Vec::new();
    while let Some(key) = queue.pop_front() {
        if !reachable.insert(key.clone()) {
            continue;
        }
        let Some(location) = proc_locations.get(&key) else {
            continue;
        };
        let location_source = location.source;
        let body_path = body_canonical_path(&key, location);
        let body = if let Some(syntax) = location.generated_syntax.as_ref() {
            generated_proc_body(
                db,
                location,
                syntax.as_ref(),
                &body_path,
                location.origin_source.unwrap_or(location_source),
                &reified_generated_decls,
                &program_registry,
            )
        } else if key.instantiation.is_some() {
            let mut head = location.head.clone();
            head.canonical_path = body_path;
            Arc::new(empty_proc_body_for_head(
                &head,
                Diagnostic::specialization_not_reified(
                    head.canonical_path.mangle(),
                    Some(location.head.source_name.span),
                ),
            ))
        } else {
            proc_body_query(
                db,
                location_source,
                crate::query_index(location.decl_index, "program graph declaration"),
            )
        };
        let (body, specialization_diagnostics) = {
            let mut context = SpecializationCollectionContext {
                proc_locations: &mut proc_locations,
                queue: &mut queue,
                source_by_module_id: &source_by_module_id,
                next_decl_ids: &mut next_specialization_decl_ids,
                reified_specializations: &mut reified_specializations,
                reified_generated_decls: &mut reified_generated_decls,
            };
            collect_specialization_uses(db, body, &mut context)
        };
        body_diagnostics
            .entry(location_source)
            .or_default()
            .extend(specialization_diagnostics);
        collect_called_proc_paths(
            &body.proc.body,
            &proc_locations,
            &source_by_module_id,
            &mut queue,
        );
        body_diagnostics
            .entry(location_source)
            .or_default()
            .extend_from_slice(&body.diagnostics);
        bodies.insert(key, body);
    }
    check_unreached_bodies(db, &proc_locations, &reachable, &mut body_diagnostics);

    finish_program_graph(
        headers,
        &proc_locations,
        bodies,
        body_diagnostics,
        reified_specializations,
        reified_generated_decls,
    )
}

/// Type-checks the procedures in the program's own modules that no entry point
/// reaches, and checks their references, so an error in one is reported
/// although it is never lowered.
/// Procedures with compile-time parameters and generated members are checked
/// for each use instead, and library modules are checked by their own builds.
fn check_unreached_bodies(
    db: &dyn Db,
    proc_locations: &ProcLocations<'_>,
    reachable: &HashSet<ProcKey>,
    body_diagnostics: &mut HashMap<SourceProgram, Vec<Diagnostic>>,
) {
    let mut unreached: Vec<_> = proc_locations
        .entries
        .iter()
        .filter(|(key, location)| {
            key.instantiation.is_none()
                && !reachable.contains(key)
                && location.generated_syntax.is_none()
                && !location.head.comptime
                && location
                    .head
                    .params
                    .iter()
                    .all(|param| param.mode == ysa_sema::ParamMode::Runtime)
                && ysa_sema::is_program_module(&location.source.path(db))
        })
        .map(|(_, location)| (location.source, location.decl_index))
        .collect();
    unreached.sort_by_key(|(_, decl_index)| *decl_index);
    for (source, decl_index) in unreached {
        let body = proc_body_query(
            db,
            source,
            crate::query_index(decl_index, "unreached program declaration"),
        );
        let diagnostics = body_diagnostics.entry(source).or_default();
        diagnostics.extend_from_slice(&body.diagnostics);
        diagnostics.extend(ysa_sema::validate_proc_reference_safety(&body.proc));
    }
}

fn collect_program_modules(
    db: &dyn Db,
    root: SourceProgram,
) -> (ProgramHeaders, ElaboratedModules) {
    let mut headers = Vec::new();
    let mut elaborated_modules = HashMap::new();
    for source in std::iter::once(root).chain(imported_source_programs_recursive(db, root)) {
        headers.push((source, typed_module_query(db, source)));
        elaborated_modules.insert(source, elaborated_module_query(db, source));
    }
    (headers, elaborated_modules)
}

fn next_specialization_decl_ids(headers: &ProgramHeaders) -> HashMap<SourceProgram, u32> {
    headers
        .iter()
        .map(|(source, typed)| {
            let next_id = typed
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
                .map_or(0, |id| id + 1);
            (*source, next_id)
        })
        .collect()
}

fn finish_program_graph(
    headers: Vec<(SourceProgram, Arc<TypedModule>)>,
    proc_locations: &ProcLocations<'_>,
    mut bodies: HashMap<ProcKey, Arc<ysa_sema::ProcBodyResult>>,
    mut body_diagnostics: HashMap<SourceProgram, Vec<Diagnostic>>,
    reified_specializations: Vec<ReifiedSpecialization>,
    reified_generated_decls: Vec<ReifiedGeneratedDecl>,
) -> ProgramGraph {
    let procedure_sources = bodies
        .iter()
        .filter_map(|(key, body)| {
            let location = proc_locations.get(key)?;
            Some((
                body.proc.canonical_path.clone(),
                location.origin_source.unwrap_or(location.source),
            ))
        })
        .collect();
    let modules = headers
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
                        source,
                        &mut bodies,
                        reified_generated_decls
                            .iter()
                            .filter(|decl| decl.owner == source)
                            .map(|decl| &decl.decl),
                    ),
                }),
            }
        })
        .collect();
    ProgramGraph {
        procedure_sources,
        modules,
        reified_specializations,
        reified_generated_decls,
    }
}

fn collect_proc_locations<'a>(
    headers: &[(SourceProgram, Arc<TypedModule>)],
    elaborated_modules: &'a HashMap<SourceProgram, Arc<ElaborationResult>>,
    source_by_module_id: &SourceProgramsByModuleId,
    include_comptime: bool,
) -> ProcLocations<'a> {
    let mut locations = ProcLocations::default();
    for (source, typed) in headers {
        let generated_decls = elaborated_modules
            .get(source)
            .map(|elaborated| generated_decls_by_id(&elaborated.module.generated_decls));
        for (decl_index, decl) in typed.module.decls.iter().enumerate() {
            let Decl::Proc(proc) = decl else {
                continue;
            };
            if proc.comptime && !include_comptime {
                continue;
            }
            let head = ysa_sema::ProcHead::from(proc.as_ref());
            let generated = generated_decls
                .as_ref()
                .and_then(|decls| decls.get(proc.decl_id.0 as usize))
                .copied()
                .flatten();
            let generated_syntax = generated.and_then(|decl| match &decl.syntax {
                Some(GeneratedDeclSyntax::Proc(syntax)) => {
                    Some(GeneratedProcSyntax::Borrowed(syntax))
                }
                Some(GeneratedDeclSyntax::Const(_)) | None => None,
            });
            let origin_source = generated
                .and_then(|decl| source_by_module_id.get(decl.provenance.origin_module_id));
            let origin_container = generated.and_then(|decl| decl.provenance.origin_container_id);
            locations.insert(
                ProcKey::source_proc(*source, proc.decl_id),
                ProcLocation {
                    source: *source,
                    decl_index,
                    head,
                    analysis_head: None,
                    generated_syntax,
                    origin_source,
                    origin_container,
                },
            );
        }
    }
    locations
}

fn generated_decls_by_id(
    generated_decls: &[ysa_sema::GeneratedDecl],
) -> Vec<Option<&ysa_sema::GeneratedDecl>> {
    let mut by_id = Vec::new();
    for decl in generated_decls {
        let decl_id = decl.head.decl_id();
        let index = decl_id.0 as usize;
        if by_id.len() <= index {
            by_id.resize(index + 1, None);
        }
        assert!(
            by_id[index].replace(decl).is_none(),
            "program graph invariant violation: duplicate generated declaration id {decl_id:?}"
        );
    }
    by_id
}

fn body_canonical_path(key: &ProcKey, location: &ProcLocation<'_>) -> CanonicalPath {
    match key.instantiation.as_ref() {
        Some(instantiation) => location
            .head
            .canonical_path
            .with_instantiation(instantiation.as_ref()),
        None => location.head.canonical_path.clone(),
    }
}

fn module_with_reachable_proc_bodies<'a>(
    module: &SemanticModule,
    source: SourceProgram,
    bodies: &mut HashMap<ProcKey, Arc<ysa_sema::ProcBodyResult>>,
    generated_decls: impl IntoIterator<Item = &'a Decl>,
) -> SemanticModule {
    let mut decls = Vec::with_capacity(module.decls.len());
    for decl in &module.decls {
        match decl {
            Decl::Proc(proc) => {
                if let Some(body) = bodies.remove(&ProcKey::source_proc(source, proc.decl_id)) {
                    decls.push(Decl::Proc(Arc::clone(&body.proc)));
                }
            }
            Decl::Protocol(_) | Decl::Const(_) | Decl::Struct(_) => decls.push(decl.clone()),
        }
    }
    let mut seen: HashSet<_> = decls
        .iter()
        .map(|decl| decl_canonical_path(decl).clone())
        .collect();
    let mut instantiated: Vec<_> = bodies
        .extract_if(|key, _| key.source == source && key.instantiation.is_some())
        .map(|(_, body)| body)
        .collect();
    instantiated.sort_by(|left, right| left.proc.canonical_path.cmp(&right.proc.canonical_path));
    for body in instantiated {
        if seen.insert(body.proc.canonical_path.clone()) {
            decls.push(Decl::Proc(Arc::clone(&body.proc)));
        }
    }
    let mut generated: Vec<_> = generated_decls
        .into_iter()
        .filter(|decl| decl_canonical_path(decl).module == module.module_key)
        .collect();
    generated.sort_by(|left, right| decl_canonical_path(left).cmp(decl_canonical_path(right)));
    for decl in generated {
        if seen.insert(decl_canonical_path(decl).clone()) {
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
        exports: module.exports.clone(),
        global_asm: module.global_asm.clone(),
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

struct SpecializationCollectionContext<'a, 'locations> {
    proc_locations: &'a mut ProcLocations<'locations>,
    queue: &'a mut VecDeque<ProcKey>,
    source_by_module_id: &'a SourceProgramsByModuleId,
    next_decl_ids: &'a mut HashMap<SourceProgram, u32>,
    reified_specializations: &'a mut Vec<ReifiedSpecialization>,
    reified_generated_decls: &'a mut Vec<ReifiedGeneratedDecl>,
}

/// Reifies every specialization the body uses, then rewrites the body's
/// caller-side signature types to the callee heads resolved against the
/// reified generated declarations.
fn collect_specialization_uses(
    db: &dyn Db,
    body: Arc<ysa_sema::ProcBodyResult>,
    context: &mut SpecializationCollectionContext<'_, '_>,
) -> (Arc<ysa_sema::ProcBodyResult>, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    for specialization_use in &body.specialization_uses {
        diagnostics.extend(collect_specialization_use(db, specialization_use, context));
    }
    let rewrites = specialized_aggregate_rewrites(
        &body.specialization_uses,
        context.proc_locations,
        context.source_by_module_id,
        &mut diagnostics,
    );
    (rewrite_body_aggregates(body, &rewrites), diagnostics)
}

fn collect_specialization_use(
    db: &dyn Db,
    specialization_use: &ysa_sema::SpecializationUse,
    context: &mut SpecializationCollectionContext<'_, '_>,
) -> Vec<Diagnostic> {
    let missing_source_diagnostic = || missing_source_generic_proc_diagnostic(specialization_use);
    let Some(source) = context
        .source_by_module_id
        .get(specialization_use.source_module_id)
    else {
        return vec![missing_source_diagnostic()];
    };
    let key = ProcKey::instantiated(
        source,
        specialization_use.source_decl_id,
        specialization_use.instantiated.instantiation.clone(),
    );
    if context.proc_locations.contains(&key) {
        context.queue.push_back(key);
        return Vec::new();
    }
    let Some(source_location) = context.proc_locations.get(&ProcKey::source_proc(
        source,
        specialization_use.source_decl_id,
    )) else {
        return vec![missing_source_diagnostic()];
    };
    let source_location_source = source_location.source;
    let source_head = &source_location.head;
    let parsed = super::parse_query(db, source_location_source);
    let elaborated = elaborated_module_query(db, source_location_source);
    let Some(source_syntax) = proc_syntax_for_head(&parsed.module, &elaborated.module, source_head)
    else {
        return vec![Diagnostic::proc_syntax_incomplete(
            ProcSyntaxAction::Specialize,
            source_head.name.as_str(),
            Some(specialization_use.call_span),
        )];
    };
    let next_decl_id = context
        .next_decl_ids
        .entry(source_location_source)
        .or_insert(0);
    let request = specialization_registration_request(
        source_head,
        source_syntax,
        specialization_use.type_args.clone(),
        specialization_use.source_module_id,
        ysa_sema::DeclId(*next_decl_id),
        specialization_use.call_span,
    );
    *next_decl_id += 1;
    let RegistrationRequest::Specialization {
        mut head, syntax, ..
    } = request
    else {
        return vec![Diagnostic::specialization_request_did_not_produce_proc(
            Some(specialization_use.call_span),
        )];
    };
    let mut analysis_head = instantiate_proc_head_with_type_args_full(
        source_head,
        specialization_use.instantiated.clone(),
        &specialization_use.type_args,
    );
    let (resolved_head, generated_type_diagnostics) =
        collect_generated_type_decls_for_specialization(
            db,
            source_location_source,
            &analysis_head,
            &syntax,
            context.reified_generated_decls,
        );
    let diagnostics = generated_type_diagnostics;
    if let Some(resolved_head) = resolved_head {
        fill_specialized_head_types(&mut head, &resolved_head);
        fill_specialized_head_types(&mut analysis_head, &resolved_head);
    }
    resolve_head_generated_types(
        &mut head,
        source_location_source,
        context.reified_generated_decls,
    );
    resolve_head_generated_types(
        &mut analysis_head,
        source_location_source,
        context.reified_generated_decls,
    );
    head.canonical_path = specialization_use.instantiated.clone();
    analysis_head.canonical_path = head.canonical_path.clone();
    let location = ProcLocation {
        source: source_location_source,
        decl_index: usize::MAX,
        head,
        analysis_head: Some(analysis_head),
        generated_syntax: Some(GeneratedProcSyntax::Owned(Arc::new(syntax))),
        origin_source: source_location
            .origin_source
            .or(Some(source_location_source)),
        origin_container: source_location.origin_container,
    };
    register_reified_specialization(context, specialization_use, key, location);
    diagnostics
}

fn register_reified_specialization<'locations>(
    context: &mut SpecializationCollectionContext<'_, 'locations>,
    specialization_use: &ysa_sema::SpecializationUse,
    key: ProcKey,
    location: ProcLocation<'locations>,
) {
    context.reified_specializations.push(ReifiedSpecialization {
        source: specialization_use.source.clone(),
        instantiated: specialization_use.instantiated.clone(),
        owner: location.source,
        decl_id: location.head.decl_id,
        call_span: specialization_use.call_span,
    });
    context.proc_locations.insert(key.clone(), location);
    context.queue.push_back(key);
}

fn missing_source_generic_proc_diagnostic(
    specialization_use: &ysa_sema::SpecializationUse,
) -> Diagnostic {
    Diagnostic::missing_source_generic_proc(
        specialization_use.source.mangle(),
        specialization_use.instantiated.mangle(),
        Some(specialization_use.call_span),
    )
}

fn fill_specialized_head_types(target: &mut ysa_sema::ProcHead, resolved: &ysa_sema::ProcHead) {
    pair_specialized_head_types(target, resolved, &mut |target, resolved| {
        *target = resolved.clone();
    });
}

/// Calls `on_pair` for every unresolved aggregate in `target`'s signature with
/// the resolved aggregate at the same structural position in `resolved`.
fn pair_specialized_head_types(
    target: &mut ysa_sema::ProcHead,
    resolved: &ysa_sema::ProcHead,
    on_pair: &mut dyn FnMut(&mut AggregateType, &AggregateType),
) {
    for param in &mut target.params {
        if let Some(resolved_param) = resolved
            .params
            .iter()
            .find(|candidate| candidate.binding.name == param.binding.name)
        {
            pair_unresolved_aggregates(&mut param.binding.ty, &resolved_param.binding.ty, on_pair);
        }
    }
    pair_unresolved_aggregates(&mut target.return_type, &resolved.return_type, on_pair);
}

fn resolve_head_generated_types(
    head: &mut ysa_sema::ProcHead,
    owner: SourceProgram,
    generated: &[ReifiedGeneratedDecl],
) {
    for param in &mut head.params {
        resolve_generated_type(&mut param.binding.ty, owner, generated);
    }
    resolve_generated_type(&mut head.return_type, owner, generated);
}

fn resolve_generated_type(
    ty: &mut ysa_sema::Type,
    owner: SourceProgram,
    generated: &[ReifiedGeneratedDecl],
) {
    match ty {
        ysa_sema::Type::Aggregate(aggregate) if !aggregate.is_resolved() => {
            let Some(item) = generated.iter().rev().find_map(|entry| {
                if entry.owner != owner {
                    return None;
                }
                match &entry.decl {
                    Decl::Struct(item) if item.name.as_ref() == aggregate.name.as_ref() => {
                        Some(item)
                    }
                    _ => None,
                }
            }) else {
                return;
            };
            aggregate.decl_id = item.decl_id;
            aggregate.module_key = Some(item.canonical_path.module.clone());
            aggregate.generated_identity = item.generated_identity.clone();
        }
        ysa_sema::Type::Slice { element, .. }
        | ysa_sema::Type::UnknownArray { element, .. }
        | ysa_sema::Type::FixedArray { element, .. }
        | ysa_sema::Type::Pointer {
            pointee: element, ..
        }
        | ysa_sema::Type::Option(element)
        | ysa_sema::Type::Atomic(element) => {
            resolve_generated_type(Arc::make_mut(element), owner, generated);
        }
        ysa_sema::Type::ErrorUnion { error, payload } => {
            resolve_generated_type(Arc::make_mut(error), owner, generated);
            resolve_generated_type(Arc::make_mut(payload), owner, generated);
        }
        ysa_sema::Type::Proc {
            params,
            return_type,
            ..
        } => {
            for param in Arc::make_mut(params) {
                resolve_generated_type(&mut param.ty, owner, generated);
            }
            resolve_generated_type(Arc::make_mut(return_type), owner, generated);
        }
        _ => {}
    }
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
    let collected = collect_registration_requests_for_proc_with_modules(
        syntax,
        head,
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
    );
    let elaborated = elaborate_declared_module_with_requests(&declared, collected.requests);
    let generated_heads = elaborated_heads(&elaborated.module);
    let resolved_head = resolve_proc_head_syntax_types(
        syntax,
        head,
        &generated_heads,
        elaborated.module.module_id,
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

fn pair_unresolved_aggregates(
    target: &mut ysa_sema::Type,
    resolved: &ysa_sema::Type,
    on_pair: &mut dyn FnMut(&mut AggregateType, &AggregateType),
) {
    match (target, resolved) {
        (ysa_sema::Type::Aggregate(target), ysa_sema::Type::Aggregate(resolved))
            if !target.is_resolved() && resolved.is_resolved() =>
        {
            on_pair(target, resolved);
        }
        (
            ysa_sema::Type::Slice {
                element: target, ..
            }
            | ysa_sema::Type::UnknownArray {
                element: target, ..
            }
            | ysa_sema::Type::FixedArray {
                element: target, ..
            }
            | ysa_sema::Type::Option(target)
            | ysa_sema::Type::Pointer {
                pointee: target, ..
            },
            ysa_sema::Type::Slice {
                element: resolved, ..
            }
            | ysa_sema::Type::UnknownArray {
                element: resolved, ..
            }
            | ysa_sema::Type::FixedArray {
                element: resolved, ..
            }
            | ysa_sema::Type::Option(resolved)
            | ysa_sema::Type::Pointer {
                pointee: resolved, ..
            },
        ) => pair_unresolved_aggregates(Arc::make_mut(target), resolved, on_pair),
        (
            ysa_sema::Type::ErrorUnion {
                error: target_error,
                payload: target_payload,
            },
            ysa_sema::Type::ErrorUnion {
                error: resolved_error,
                payload: resolved_payload,
            },
        ) => {
            pair_unresolved_aggregates(Arc::make_mut(target_error), resolved_error, on_pair);
            pair_unresolved_aggregates(Arc::make_mut(target_payload), resolved_payload, on_pair);
        }
        (
            ysa_sema::Type::Proc {
                params: target_params,
                return_type: target_return,
                ..
            },
            ysa_sema::Type::Proc {
                params: resolved_params,
                return_type: resolved_return,
                ..
            },
        ) => {
            for (target_param, resolved_param) in Arc::make_mut(target_params)
                .iter_mut()
                .zip(resolved_params.iter())
            {
                pair_unresolved_aggregates(&mut target_param.ty, &resolved_param.ty, on_pair);
            }
            pair_unresolved_aggregates(Arc::make_mut(target_return), resolved_return, on_pair);
        }
        _ => {}
    }
}

/// Unresolved caller-side aggregates paired with the aggregates the
/// program graph resolved for the same specialized callee signature.
#[derive(Default)]
struct AggregateRewrites {
    entries: Vec<(AggregateType, AggregateType)>,
}

impl AggregateRewrites {
    fn insert(
        &mut self,
        unresolved: &AggregateType,
        resolved: &AggregateType,
        call_span: ysa_diagnostics::Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        match self.get(unresolved) {
            Some(existing) if existing == resolved => {}
            Some(_) => diagnostics.push(Diagnostic::generated_declaration_canonical_path_conflict(
                unresolved.name.as_ref(),
                Some(call_span),
            )),
            None => self.entries.push((unresolved.clone(), resolved.clone())),
        }
    }

    fn get(&self, unresolved: &AggregateType) -> Option<&AggregateType> {
        self.entries
            .iter()
            .find_map(|(from, to)| (from == unresolved).then_some(to))
    }
}

/// Pairs each specialization use's caller-side signature (the generic head
/// with type arguments substituted, exactly what the type checker resolved in
/// the caller's scope) with the reified callee head.
fn specialized_aggregate_rewrites(
    uses: &[ysa_sema::SpecializationUse],
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    diagnostics: &mut Vec<Diagnostic>,
) -> AggregateRewrites {
    let mut rewrites = AggregateRewrites::default();
    for specialization_use in uses {
        // A use whose source or reified callee is missing was already reported
        // by `collect_specialization_use`; there is no resolved head to pair.
        let Some(source) = source_by_module_id.get(specialization_use.source_module_id) else {
            continue;
        };
        let key = ProcKey::instantiated(
            source,
            specialization_use.source_decl_id,
            specialization_use.instantiated.instantiation.clone(),
        );
        let generic_key = ProcKey::source_proc(source, specialization_use.source_decl_id);
        let (Some(callee), Some(generic)) = (
            proc_locations.entries.get(&key),
            proc_locations.entries.get(&generic_key),
        ) else {
            continue;
        };
        let mut caller_head = instantiate_proc_head_with_type_args_full(
            &generic.head,
            specialization_use.instantiated.clone(),
            &specialization_use.type_args,
        );
        pair_specialized_head_types(
            &mut caller_head,
            callee.analysis_head(),
            &mut |unresolved, resolved| {
                rewrites.insert(
                    unresolved,
                    resolved,
                    specialization_use.call_span,
                    diagnostics,
                );
            },
        );
    }
    rewrites
}

fn rewrite_body_aggregates(
    mut body: Arc<ysa_sema::ProcBodyResult>,
    rewrites: &AggregateRewrites,
) -> Arc<ysa_sema::ProcBodyResult> {
    if rewrites.entries.is_empty() {
        return body;
    }
    let result = Arc::make_mut(&mut body);
    AggregateRewriter { rewrites }.fold_block(&mut Arc::make_mut(&mut result.proc).body);
    for fact in &mut result.expr_facts {
        rewrite_type(&mut fact.ty, rewrites);
        if let Some(value) = fact.const_value.as_mut() {
            rewrite_value(value, rewrites);
        }
    }
    body
}

struct AggregateRewriter<'a> {
    rewrites: &'a AggregateRewrites,
}

impl AggregateRewriter<'_> {
    fn rewrite_pattern(&self, pattern: &mut ysa_sema::MatchPattern) {
        match pattern {
            ysa_sema::MatchPattern::Binding(binding) => {
                rewrite_type(&mut binding.ty, self.rewrites);
            }
            ysa_sema::MatchPattern::TagVariant {
                payload: Some(payload),
                ..
            }
            | ysa_sema::MatchPattern::OptionSome { payload, .. } => self.rewrite_pattern(payload),
            ysa_sema::MatchPattern::Struct { fields, .. } => {
                for field in fields {
                    self.rewrite_pattern(&mut field.pattern);
                }
            }
            ysa_sema::MatchPattern::TagVariant { payload: None, .. }
            | ysa_sema::MatchPattern::Wildcard(_)
            | ysa_sema::MatchPattern::Int(..)
            | ysa_sema::MatchPattern::IntRange { .. }
            | ysa_sema::MatchPattern::Bool(..)
            | ysa_sema::MatchPattern::String(..)
            | ysa_sema::MatchPattern::OptionNone(_) => {}
        }
    }
}

impl SemaFolder for AggregateRewriter<'_> {
    fn fold_stmt(&mut self, statement: &mut ysa_sema::Stmt) {
        match statement {
            ysa_sema::Stmt::Bind { binding, .. } => rewrite_type(&mut binding.ty, self.rewrites),
            ysa_sema::Stmt::Match { arms, .. } => {
                for arm in arms {
                    self.rewrite_pattern(&mut arm.pattern);
                }
            }
            ysa_sema::Stmt::For(statement) => {
                for binding in &mut statement.bindings {
                    rewrite_type(&mut binding.ty, self.rewrites);
                }
                match &mut statement.source {
                    ysa_sema::ForSource::Slice { element_ty: ty, .. }
                    | ysa_sema::ForSource::Range { ty, .. } => rewrite_type(ty, self.rewrites),
                }
            }
            ysa_sema::Stmt::Assign { .. }
            | ysa_sema::Stmt::While(_)
            | ysa_sema::Stmt::Asm(_)
            | ysa_sema::Stmt::Defer { .. }
            | ysa_sema::Stmt::Break { .. }
            | ysa_sema::Stmt::Continue { .. }
            | ysa_sema::Stmt::Give { .. }
            | ysa_sema::Stmt::Return { .. }
            | ysa_sema::Stmt::Discard(_)
            | ysa_sema::Stmt::Expr(_) => {}
        }
        walk_stmt_mut(self, statement);
    }

    fn fold_place(&mut self, place: &mut ysa_sema::Place) {
        rewrite_type(&mut place.ty, self.rewrites);
        walk_place_mut(self, place);
    }

    fn fold_expr(&mut self, expr: &mut ysa_sema::Expr) {
        rewrite_type(&mut expr.ty, self.rewrites);
        if let Some(value) = expr.const_value.as_mut() {
            rewrite_value(value, self.rewrites);
        }
        match &mut expr.kind {
            ysa_sema::ExprKind::Catch { binding, .. } => {
                if let Some(binding) = binding.as_mut() {
                    rewrite_type(&mut binding.ty, self.rewrites);
                }
            }
            ysa_sema::ExprKind::StructTypeLiteral(fields) => {
                for field in fields {
                    rewrite_type(&mut field.ty, self.rewrites);
                }
            }
            _ => {}
        }
        walk_expr_mut(self, expr);
    }
}

fn rewrite_value(value: &mut Value, rewrites: &AggregateRewrites) {
    match value {
        Value::Type(ty)
        | Value::Null(ty)
        | Value::ProcRef { ty, .. }
        | Value::ExternProc { ty, .. } => rewrite_type(ty, rewrites),
        Value::Struct(fields) => {
            for (_, field) in fields {
                rewrite_value(field, rewrites);
            }
        }
        Value::Array(values) => {
            for value in values {
                rewrite_value(value, rewrites);
            }
        }
        Value::OptionSome(inner) => rewrite_value(inner, rewrites),
        Value::Variant { tag, payload, .. } => {
            if let Some(resolved) = rewrites.get(tag) {
                *tag = resolved.clone();
            }
            if let Some(payload) = payload {
                rewrite_value(payload, rewrites);
            }
        }
        Value::Int(_)
        | Value::Float(_)
        | Value::Bool(_)
        | Value::String(_)
        | Value::Abi(_)
        | Value::ExternGcMode(_)
        | Value::RecursionContract(_)
        | Value::ExternCallbackBinding(_)
        | Value::MemoryOrder(_)
        | Value::OptionNone
        | Value::Builtin(_) => {}
    }
}

fn rewrite_type(ty: &mut ysa_sema::Type, rewrites: &AggregateRewrites) {
    if let Some(rewritten) = rewritten_type(ty, rewrites) {
        *ty = rewritten;
    }
}

/// Returns the rewritten type only when it contains a rewritten aggregate, so
/// unaffected types keep their shared `Arc` nodes without allocating.
fn rewritten_type(ty: &ysa_sema::Type, rewrites: &AggregateRewrites) -> Option<ysa_sema::Type> {
    use ysa_sema::Type;
    let rewritten_child = |child: &Arc<Type>| rewritten_type(child, rewrites).map(Arc::new);
    match ty {
        Type::Aggregate(aggregate) => rewrites.get(aggregate).cloned().map(Type::Aggregate),
        Type::Slice {
            element,
            zero_terminated,
            mutable,
        } => Some(Type::Slice {
            element: rewritten_child(element)?,
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => Some(Type::UnknownArray {
            element: rewritten_child(element)?,
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        Type::FixedArray { element, len } => Some(Type::FixedArray {
            element: rewritten_child(element)?,
            len: *len,
        }),
        Type::Pointer { pointee, mutable } => Some(Type::Pointer {
            pointee: rewritten_child(pointee)?,
            mutable: *mutable,
        }),
        Type::Option(inner) => rewritten_child(inner).map(Type::Option),
        Type::Atomic(inner) => rewritten_child(inner).map(Type::Atomic),
        Type::ErrorUnion { error, payload } => {
            let new_error = rewritten_child(error);
            let new_payload = rewritten_child(payload);
            if new_error.is_none() && new_payload.is_none() {
                return None;
            }
            Some(Type::ErrorUnion {
                error: new_error.unwrap_or_else(|| Arc::clone(error)),
                payload: new_payload.unwrap_or_else(|| Arc::clone(payload)),
            })
        }
        Type::Proc {
            params,
            return_type,
        } => rewritten_proc_type(params, return_type, rewrites),
        _ => None,
    }
}

fn rewritten_proc_type(
    params: &ysa_sema::ProcTypeParams,
    return_type: &Arc<ysa_sema::Type>,
    rewrites: &AggregateRewrites,
) -> Option<ysa_sema::Type> {
    let new_params = params
        .iter()
        .map(|param| rewritten_type(&param.ty, rewrites))
        .collect::<Vec<_>>();
    let new_return = rewritten_type(return_type, rewrites).map(Arc::new);
    if new_return.is_none() && new_params.iter().all(Option::is_none) {
        return None;
    }
    let mut params = Arc::clone(params);
    for (param, new_ty) in Arc::make_mut(&mut params).iter_mut().zip(new_params) {
        if let Some(new_ty) = new_ty {
            param.ty = new_ty;
        }
    }
    Some(ysa_sema::Type::Proc {
        params,
        return_type: new_return.unwrap_or_else(|| Arc::clone(return_type)),
    })
}

fn collect_called_proc_paths(
    block: &ysa_sema::Block,
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    queue: &mut VecDeque<ProcKey>,
) {
    CalledProcedures {
        proc_locations,
        source_by_module_id,
        queue,
    }
    .visit_block(block);
}

struct CalledProcedures<'a, 'locations> {
    proc_locations: &'a ProcLocations<'locations>,
    source_by_module_id: &'a SourceProgramsByModuleId,
    queue: &'a mut VecDeque<ProcKey>,
}

impl<'expr> SemaVisitor<'expr> for CalledProcedures<'_, '_> {
    fn visit_expr(&mut self, expr: &'expr ysa_sema::Expr) {
        enqueue_proc_ref_value(
            expr,
            self.proc_locations,
            self.source_by_module_id,
            self.queue,
        );
        match &expr.kind {
            ysa_sema::ExprKind::Call(callee, _) => {
                if let Some(resolved) = expr.resolved_to.as_ref().or(callee.resolved_to.as_ref()) {
                    enqueue_resolved_proc(
                        resolved,
                        self.proc_locations,
                        self.source_by_module_id,
                        self.queue,
                    );
                }
            }
            ysa_sema::ExprKind::ProtocolObject { methods, .. } => {
                for method in methods {
                    enqueue_resolved_proc(
                        method,
                        self.proc_locations,
                        self.source_by_module_id,
                        self.queue,
                    );
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

fn enqueue_proc_ref_value(
    expr: &ysa_sema::Expr,
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    queue: &mut VecDeque<ProcKey>,
) {
    if let Some(Value::ProcRef {
        canonical_path,
        module_id,
        decl_id,
        ..
    }) = expr.const_value.as_ref()
        && let Some(source) = source_by_module_id.get(*module_id)
    {
        proc_locations.enqueue_if_known(
            ProcKey::instantiated(source, *decl_id, canonical_path.instantiation.clone()),
            queue,
        );
    }
}

fn enqueue_resolved_proc(
    resolved: &ysa_sema::ResolvedName,
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    queue: &mut VecDeque<ProcKey>,
) {
    let Some(decl_id) = resolved.decl_id else {
        return;
    };
    let Some(source) = source_by_module_id.get(resolved.definition_module_id) else {
        return;
    };
    proc_locations.enqueue_if_known(
        ProcKey::instantiated(
            source,
            decl_id,
            resolved
                .canonical_path
                .as_ref()
                .and_then(|path| path.instantiation.clone()),
        ),
        queue,
    );
}
