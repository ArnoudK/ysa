use std::{collections::HashMap, sync::Arc};

use salsa::Setter;
use ysa_diagnostics::{Diagnostic, SourceFile, Span};
use ysa_midend::optimize;
use ysa_mir::{MirModule, lower_to_mir};
use ysa_sema::{
    Decl, DeclHead, DeclaredModule, ElaborationResult, ExprFact, ModuleKey, ModuleRegistry,
    ProcBodyResult, RequestCollectionResult, SemanticModule, StructTable, Type, TypeReference,
    TypedModule, Value, analyze_proc_body, build_declared_module, builtin_module_registry,
    collect_decl_table, collect_registration_requests, collect_struct_table,
    collect_struct_table_from_heads, collect_type_references,
    elaborate_declared_module_with_requests, elaborated_heads, source_module_members_from_heads,
    typecheck_elaborated_module, validate_semantic_module,
};
use ysa_syntax::{ModuleSyntax, ParseResult, parse};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(pub u32);

#[derive(Clone, Debug)]
pub struct QueryResult<T> {
    pub value: Arc<T>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverInfo {
    pub ty: String,
    pub note: Option<String>,
    pub definition: Option<DefinitionLocation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionLocation {
    pub module_key: ModuleKey,
    pub source_path: Option<String>,
    pub span: Span,
}

#[salsa::input]
struct SourceProgram {
    path: String,
    text: String,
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
    Arc::new(collect_registration_requests(&parsed.module, &declared))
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
    let heads = elaborated_heads(&elaborated.module);
    let struct_table = collect_struct_table_from_heads(&heads);
    let decl_table = collect_decl_table(&heads);
    let module_registry = module_registry_query(db);
    let proc_syntaxes = collect_proc_syntaxes(&parsed.module);
    let proc_position = heads[..proc_index as usize]
        .iter()
        .filter(|head| matches!(head, DeclHead::Proc(_)))
        .count();
    let Some(proc_syntax) = proc_syntaxes.get(proc_position) else {
        panic!("expected proc syntax at index {}", proc_index);
    };
    let Some(head) = heads.get(proc_index as usize).and_then(|head| match head {
        DeclHead::Proc(head) => Some(head),
        DeclHead::Struct(_) => None,
    }) else {
        panic!("expected proc head at index {}", proc_index);
    };
    let head_refs = heads.iter().collect::<Vec<_>>();
    Arc::new(analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    ))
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
    let typed = typecheck_elaborated_module(
        &parsed.module,
        &elaborated.module,
        &module_registry_query(db),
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
fn module_registry_query(db: &dyn Db) -> Arc<ModuleRegistry> {
    let mut registry = builtin_module_registry();
    for source in db.all_sources() {
        let elaborated = elaborated_module_query(db, source);
        let module_path = elaborated.module.canonical_path.clone();
        let heads = elaborated_heads(&elaborated.module);
        registry.insert(
            module_path,
            source_module_members_from_heads(elaborated.module.root_container, &heads),
        );
    }
    Arc::new(registry)
}

#[salsa::tracked]
fn type_references_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<TypeReference>> {
    let parsed = parse_query(db, source);
    let struct_table = struct_table_query(db, source);
    Arc::new(collect_type_references(&parsed.module, &struct_table))
}

#[salsa::tracked]
fn mir_query(db: &dyn Db, source: SourceProgram) -> Arc<MirModule> {
    let typed = typed_module_query(db, source);
    let mut mir = lower_to_mir(&typed.module);
    mir.line_starts = compute_line_starts(&source.text(db));
    Arc::new(optimize(mir))
}

#[salsa::tracked]
fn diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let parsed = parse_query(db, source);
    let mut diagnostics = parsed.diagnostics.clone();
    let typed = typed_module_query(db, source);
    diagnostics.extend(typed.diagnostics.clone());
    Arc::new(diagnostics)
}

fn collect_proc_syntaxes<'a>(module: &'a ModuleSyntax) -> Vec<&'a ysa_syntax::ProcSyntax> {
    let mut procs = Vec::new();
    collect_proc_syntaxes_from_items(&module.items, &mut procs);
    procs
}

fn collect_proc_syntaxes_from_items<'a>(
    items: &'a [ysa_syntax::ItemSyntax],
    procs: &mut Vec<&'a ysa_syntax::ProcSyntax>,
) {
    for item in items {
        match item {
            ysa_syntax::ItemSyntax::Proc(proc) => procs.push(proc),
            ysa_syntax::ItemSyntax::Struct(item) => {
                for member in &item.members {
                    if let ysa_syntax::StructMemberSyntax::Item(item) = member {
                        collect_proc_syntaxes_from_items(std::slice::from_ref(item), procs);
                    }
                }
            }
            ysa_syntax::ItemSyntax::Tag(_) | ysa_syntax::ItemSyntax::Error(_) => {}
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
}

#[salsa::db]
pub struct Database {
    storage: salsa::Storage<Self>,
    next_source_id: u32,
    sources: HashMap<SourceId, SourceProgram>,
}

impl Default for Database {
    fn default() -> Self {
        Self {
            storage: salsa::Storage::default(),
            next_source_id: 0,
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
}

impl Database {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_source(path: impl Into<String>, text: impl Into<String>) -> (Self, SourceId) {
        let mut db = Self::new();
        let source_id = db.insert_source(path, text);
        (db, source_id)
    }

    pub fn insert_source(&mut self, path: impl Into<String>, text: impl Into<String>) -> SourceId {
        let source_id = SourceId(self.next_source_id);
        self.next_source_id += 1;
        let source = SourceProgram::new(self, path.into(), text.into());
        self.sources.insert(source_id, source);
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
            diagnostics: self.diagnostics(source_id),
        }
    }

    pub fn diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let source = self.lookup_source(source_id);
        (*diagnostics_query(self, source)).clone()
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

    fn find_definition_note_at_location(&self, definition: &DefinitionLocation) -> Option<String> {
        let ModuleKey::SourcePath(path) = &definition.module_key else {
            return None;
        };
        let source_id = self.source_id_for_path(path)?;
        let typed = self.typed_module(source_id).value;
        find_definition_note(&typed.module, definition.span)
    }
}

fn find_definition_note(module: &SemanticModule, definition: Span) -> Option<String> {
    for decl in &module.decls {
        match decl {
            Decl::Struct(item) if item.definition_span == definition => {
                return item.note.as_ref().map(|note| note.join("\n"));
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

fn display_type(ty: &Type) -> String {
    match ty {
        Type::Type => "type".to_string(),
        Type::Bool => "bool".to_string(),
        Type::I8 => "i8".to_string(),
        Type::I16 => "i16".to_string(),
        Type::I32 => "i32".to_string(),
        Type::I64 => "i64".to_string(),
        Type::U8 => "u8".to_string(),
        Type::U16 => "u16".to_string(),
        Type::U32 => "u32".to_string(),
        Type::U64 => "u64".to_string(),
        Type::Isize => "isize".to_string(),
        Type::Usize => "usize".to_string(),
        Type::F32 => "f32".to_string(),
        Type::F64 => "f64".to_string(),
        Type::String => "string".to_string(),
        Type::Slice(element) => format!("[]{}", display_type(element)),
        Type::Option(inner) => format!("?{}", display_type(inner)),
        Type::ErrorUnion { error, payload } => {
            format!("{}!{}", display_type(error), display_type(payload))
        }
        Type::Pointer { pointee, mutable } => {
            if *mutable {
                format!("^mut {}", display_type(pointee))
            } else {
                format!("^{}", display_type(pointee))
            }
        }
        Type::Aggregate(aggregate) => aggregate.name.clone(),
        Type::Module(_) => "module".to_string(),
        Type::ConstInt => "untyped int".to_string(),
        Type::Unit => "unit".to_string(),
        Type::Unknown => "_".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use ysa_diagnostics::Span;
    use ysa_sema::{CanonicalPath, Decl, ModuleKey, Type, Value};

    use super::{Database, DefinitionLocation, HoverInfo};

    #[test]
    fn exposes_parse_sema_and_mir_queries() {
        let source = r#"
            Vec2 :: struct {
                x : isize,
                y : isize,
            }

            main :: proc (input: mut Vec2,) isize {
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
            main :: proc () isize {
                value :: 1
                return value
            }
        "#;
        let bad = r#"
            main :: proc () isize {
                value :: true
                return value
            }
        "#;

        let (mut db, source_id) = Database::from_source("<test>", good);
        assert!(db.diagnostics(source_id).is_empty());

        db.update_source(source_id, bad);
        let diagnostics = db.diagnostics(source_id);
        assert!(
            diagnostics
                .iter()
                .any(|diag| diag.message.contains("Return type mismatch.")),
            "{diagnostics:?}"
        );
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
        let diagnostics = db.diagnostics(source_id);
        assert!(
            diagnostics.iter().any(|diag| diag
                .message
                .contains("cannot take the address of a non-place expression")),
            "{diagnostics:?}"
        );
        let _ = db.mir(source_id);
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
        let diagnostics = db.diagnostics(source_id);
        assert!(
            diagnostics.iter().any(|diag| diag
                .message
                .contains("cannot dereference nullable pointer; handle `?T` with `match` first")),
            "{diagnostics:?}"
        );
        let _ = db.mir(source_id);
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
        let diagnostics = db.diagnostics(source_id);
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
            main :: proc (input: mut isize,) isize {
                ; value note
                value :: input
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("<test>", source);
        let input_use = source.find("input\n").unwrap();
        let value_use = source.rfind("value").unwrap();
        let input_def = source.find("input: mut isize").unwrap();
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
            main :: proc (input: mut isize,) isize {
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
                ty: "isize".to_string(),
                note: None,
                definition: Some(DefinitionLocation {
                    module_key: ModuleKey::SourcePath("<test>".to_string()),
                    source_path: Some("<test>".to_string()),
                    span: Span::new(
                        source.find("input: mut isize").unwrap(),
                        source.find("input: mut isize").unwrap() + "input".len()
                    ),
                }),
            })
        );
        assert_eq!(
            db.hover_at(source_id, value_use),
            Some(HoverInfo {
                ty: "isize".to_string(),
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
                x : isize,
                y : isize,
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
                x : isize,

                ; zero note
                zero :: proc() isize {
                    return 0
                }
            }

            main :: proc() isize {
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
                ty: "_".to_string(),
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
        let typed = db.typed_module(source_id).value;
        let Decl::Proc(proc) = &typed.module.decls[0] else {
            panic!("expected proc");
        };
        let ysa_sema::Stmt::Bind { binding, value, .. } = &proc.body.statements[0] else {
            panic!("expected import binding");
        };
        assert_eq!(binding.name, "std");
        assert_eq!(
            value.ty,
            Type::Module(CanonicalPath::new(ModuleKey::Builtin(
                "builtin:std".to_string()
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
            add :: proc() isize {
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

        let typed = db.typed_module(main_id).value;
        let Decl::Proc(proc) = &typed.module.decls[0] else {
            panic!("expected proc");
        };
        let ysa_sema::Stmt::Bind { value, .. } = &proc.body.statements[1] else {
            panic!("expected imported member binding");
        };
        assert_eq!(value.ty, Type::Unknown);
    }

    #[test]
    fn hover_reports_slice_and_pointer_types() {
        let source = r#"
            main :: proc(
                bytes: []u8,
            ) u64 {
                length : u64 : bytes.len
                head : ^u8 : bytes.ptr
                return length
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let len_use = source.find("bytes.len").unwrap() + "bytes.".len();
        let ptr_use = source.find("bytes.ptr").unwrap() + "bytes.".len();

        assert_eq!(db.hover_at(source_id, len_use).unwrap().ty, "u64");
        assert_eq!(db.hover_at(source_id, ptr_use).unwrap().ty, "^u8");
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
                value : i32 : 7
                return value
            }
        "#;

        let (db, source_id) = Database::from_source("src/main.ysa", source);
        let mir = db.mir(source_id).value;

        assert_eq!(mir.functions.len(), 1);
        assert_eq!(mir.functions[0].locals.len(), 1);
        assert_eq!(mir.functions[0].blocks[0].statements.len(), 1);
    }
}
