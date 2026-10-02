use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, ProcSyntaxAction};
use ysa_sema::{
    CanonicalPath, ComptimeModuleInput, ContainerId, Decl, DeclId, ElaborationResult,
    GeneratedDeclSyntax, RegistrationRequest, SemanticModule, Stmt, TypedModule, Value,
    collect_registration_requests_for_proc_with_modules, elaborate_declared_module_with_requests,
    resolve_proc_head_syntax_types, specialization_registration_request, substitute_type_args,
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
        for (key, location) in &self.entries {
            if location.source == root && location.head.name == "main" {
                queue.push_back(key.clone());
            }
        }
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
    let mut program_registry = ysa_sema::ModuleRegistry::new();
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
        let specialization_diagnostics = {
            let mut context = SpecializationCollectionContext {
                proc_locations: &mut proc_locations,
                queue: &mut queue,
                source_by_module_id: &source_by_module_id,
                next_decl_ids: &mut next_specialization_decl_ids,
                reified_specializations: &mut reified_specializations,
                reified_generated_decls: &mut reified_generated_decls,
            };
            collect_specialization_uses(db, &body.specialization_uses, &mut context)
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

    finish_program_graph(
        headers,
        &proc_locations,
        bodies,
        body_diagnostics,
        reified_specializations,
        reified_generated_decls,
    )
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
                    decls.push(Decl::Proc(Arc::new(proc_decl_from_body(body))));
                }
            }
            Decl::Protocol(_) | Decl::Const(_) | Decl::Struct(_) => decls.push(decl.clone()),
        }
    }
    for (_, body) in bodies.extract_if(|key, _| key.source == source && key.instantiation.is_some())
    {
        if !decls
            .iter()
            .any(|existing| decl_canonical_path(existing) == &body.proc.canonical_path)
        {
            decls.push(Decl::Proc(Arc::new(proc_decl_from_body(body))));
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
        exports: module.exports.clone(),
        global_asm: module.global_asm.clone(),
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

struct SpecializationCollectionContext<'a, 'locations> {
    proc_locations: &'a mut ProcLocations<'locations>,
    queue: &'a mut VecDeque<ProcKey>,
    source_by_module_id: &'a SourceProgramsByModuleId,
    next_decl_ids: &'a mut HashMap<SourceProgram, u32>,
    reified_specializations: &'a mut Vec<ReifiedSpecialization>,
    reified_generated_decls: &'a mut Vec<ReifiedGeneratedDecl>,
}

fn collect_specialization_uses(
    db: &dyn Db,
    uses: &[ysa_sema::SpecializationUse],
    context: &mut SpecializationCollectionContext<'_, '_>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for specialization_use in uses {
        diagnostics.extend(collect_specialization_use(db, specialization_use, context));
    }
    diagnostics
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
    for param in &mut target.params {
        if let Some(resolved_param) = resolved
            .params
            .iter()
            .find(|candidate| candidate.binding.name == param.binding.name)
        {
            fill_unresolved_aggregates(&mut param.binding.ty, &resolved_param.binding.ty);
        }
    }
    fill_unresolved_aggregates(&mut target.return_type, &resolved.return_type);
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

fn fill_unresolved_aggregates(target: &mut ysa_sema::Type, resolved: &ysa_sema::Type) {
    match (target, resolved) {
        (ysa_sema::Type::Aggregate(target), ysa_sema::Type::Aggregate(resolved))
            if !target.is_resolved() && resolved.is_resolved() =>
        {
            *target = resolved.clone();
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
        ) => fill_unresolved_aggregates(Arc::make_mut(target), resolved),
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
            fill_unresolved_aggregates(Arc::make_mut(target_error), resolved_error);
            fill_unresolved_aggregates(Arc::make_mut(target_payload), resolved_payload);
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
                fill_unresolved_aggregates(&mut target_param.ty, &resolved_param.ty);
            }
            fill_unresolved_aggregates(Arc::make_mut(target_return), resolved_return);
        }
        _ => {}
    }
}

fn collect_called_proc_paths(
    block: &ysa_sema::Block,
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    queue: &mut VecDeque<ProcKey>,
) {
    for statement in &block.statements {
        collect_called_proc_paths_from_stmt(statement, proc_locations, source_by_module_id, queue);
    }
}

fn collect_called_proc_paths_from_stmt(
    statement: &Stmt,
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    queue: &mut VecDeque<ProcKey>,
) {
    match statement {
        Stmt::Bind { value, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, source_by_module_id, queue);
        }
        Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, source_by_module_id, queue);
        }
        Stmt::Match { value, arms, .. } => {
            collect_called_proc_paths_from_expr(value, proc_locations, source_by_module_id, queue);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    collect_called_proc_paths_from_expr(
                        guard,
                        proc_locations,
                        source_by_module_id,
                        queue,
                    );
                }
                collect_called_proc_paths(&arm.block, proc_locations, source_by_module_id, queue);
            }
        }
        Stmt::For(statement) => {
            match &statement.source {
                ysa_sema::ForSource::Slice { value, .. } => {
                    collect_called_proc_paths_from_expr(
                        value,
                        proc_locations,
                        source_by_module_id,
                        queue,
                    );
                }
                ysa_sema::ForSource::Range { start, end, .. } => {
                    collect_called_proc_paths_from_expr(
                        start,
                        proc_locations,
                        source_by_module_id,
                        queue,
                    );
                    collect_called_proc_paths_from_expr(
                        end,
                        proc_locations,
                        source_by_module_id,
                        queue,
                    );
                }
            }
            collect_called_proc_paths(&statement.body, proc_locations, source_by_module_id, queue);
        }
        Stmt::While(statement) => {
            collect_called_proc_paths_from_expr(
                &statement.condition,
                proc_locations,
                source_by_module_id,
                queue,
            );
            collect_called_proc_paths(&statement.body, proc_locations, source_by_module_id, queue);
        }
        Stmt::Defer { block, .. } => {
            collect_called_proc_paths(block, proc_locations, source_by_module_id, queue);
        }
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                collect_called_proc_paths_from_expr(
                    value,
                    proc_locations,
                    source_by_module_id,
                    queue,
                );
            }
        }
        Stmt::Discard(expr) | Stmt::Expr(expr) => {
            collect_called_proc_paths_from_expr(expr, proc_locations, source_by_module_id, queue);
        }
        Stmt::Asm(_) | Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

fn collect_called_proc_paths_from_expr(
    expr: &ysa_sema::Expr,
    proc_locations: &ProcLocations<'_>,
    source_by_module_id: &SourceProgramsByModuleId,
    queue: &mut VecDeque<ProcKey>,
) {
    enqueue_proc_ref_value(expr, proc_locations, source_by_module_id, queue);
    match &expr.kind {
        ysa_sema::ExprKind::Call(callee, args) => {
            if let Some(resolved) = expr.resolved_to.as_ref().or(callee.resolved_to.as_ref()) {
                enqueue_resolved_proc(resolved, proc_locations, source_by_module_id, queue);
            }
            collect_called_proc_paths_from_expr(callee, proc_locations, source_by_module_id, queue);
            for arg in args {
                collect_called_proc_paths_from_expr(
                    arg,
                    proc_locations,
                    source_by_module_id,
                    queue,
                );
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
            collect_called_proc_paths_from_expr(inner, proc_locations, source_by_module_id, queue);
        }
        ysa_sema::ExprKind::ProtocolObject { object, methods } => {
            for method in methods {
                enqueue_resolved_proc(method, proc_locations, source_by_module_id, queue);
            }
            collect_called_proc_paths_from_expr(object, proc_locations, source_by_module_id, queue);
        }
        ysa_sema::ExprKind::ProtocolMethod { object, .. } => {
            collect_called_proc_paths_from_expr(object, proc_locations, source_by_module_id, queue);
        }
        ysa_sema::ExprKind::SliceIndex(lhs, rhs)
        | ysa_sema::ExprKind::OrElse(lhs, rhs)
        | ysa_sema::ExprKind::Binary(lhs, _, rhs)
        | ysa_sema::ExprKind::Compare(lhs, _, rhs) => {
            collect_called_proc_paths_from_expr(lhs, proc_locations, source_by_module_id, queue);
            collect_called_proc_paths_from_expr(rhs, proc_locations, source_by_module_id, queue);
        }
        ysa_sema::ExprKind::SliceRange { base, start, end } => {
            collect_called_proc_paths_from_expr(base, proc_locations, source_by_module_id, queue);
            collect_called_proc_paths_from_expr(start, proc_locations, source_by_module_id, queue);
            if let Some(end) = end {
                collect_called_proc_paths_from_expr(
                    end,
                    proc_locations,
                    source_by_module_id,
                    queue,
                );
            }
        }
        ysa_sema::ExprKind::Catch { expr, block, .. } => {
            collect_called_proc_paths_from_expr(expr, proc_locations, source_by_module_id, queue);
            collect_called_proc_paths(block, proc_locations, source_by_module_id, queue);
        }
        ysa_sema::ExprKind::StructValueLiteral(fields) => {
            for field in fields {
                collect_called_proc_paths_from_expr(
                    &field.value,
                    proc_locations,
                    source_by_module_id,
                    queue,
                );
            }
        }
        ysa_sema::ExprKind::ArrayValueLiteral(values) => {
            for value in values {
                collect_called_proc_paths_from_expr(
                    value,
                    proc_locations,
                    source_by_module_id,
                    queue,
                );
            }
        }
        ysa_sema::ExprKind::TagValueLiteral { value, .. } => {
            if let Some(value) = value {
                collect_called_proc_paths_from_expr(
                    value,
                    proc_locations,
                    source_by_module_id,
                    queue,
                );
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
