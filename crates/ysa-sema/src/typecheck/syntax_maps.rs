use ysa_syntax as syntax;
use ysa_syntax::syntax_visit::{SyntaxVisitor, walk_item};

use crate::{
    ContainerId, DeclHead, DeclId, DeclTable, Diagnostic, ElaboratedModule, GeneratedDeclSyntax,
    ModuleId, ModuleKey, ModuleRegistry, Provenance,
};

pub(super) fn collect_source_syntax_maps<'a>(
    module: &'a syntax::ModuleSyntax,
    decl_table: &DeclTable,
) -> SourceSyntaxMaps<'a> {
    let mut collector = SourceSyntaxMapCollector {
        container_id: ContainerId(0),
        decl_table,
        procs: DeclIdMap::new(),
        consts: DeclIdMap::new(),
        diagnostics: Vec::new(),
    };
    collector.visit_module(module);
    SourceSyntaxMaps {
        procs: collector.procs,
        consts: collector.consts,
        diagnostics: collector.diagnostics,
    }
}

pub(super) struct SourceSyntaxMaps<'a> {
    pub(super) procs: DeclIdMap<&'a syntax::ProcSyntax>,
    pub(super) consts: DeclIdMap<&'a syntax::ConstSyntax>,
    pub(super) diagnostics: Vec<Diagnostic>,
}

pub(super) struct GeneratedSyntaxMaps<'a> {
    pub(super) structs: DeclIdMap<&'a Provenance>,
    pub(super) procs: DeclIdMap<GeneratedProcSyntax<'a>>,
    pub(super) consts: DeclIdMap<&'a syntax::ConstSyntax>,
}

pub(super) struct GeneratedProcSyntax<'a> {
    pub(super) syntax: &'a syntax::ProcSyntax,
    provenance: &'a Provenance,
}

#[derive(Clone, Copy)]
/// Explicit lexical resolution context and owning container for procedure body analysis.
pub struct ProcBodyAnalysisContext<'a> {
    pub(crate) decl_table: &'a DeclTable,
    pub(crate) module: &'a ModuleKey,
    pub(crate) module_id: ModuleId,
    pub(crate) lexical_container: ContainerId,
    pub(crate) container: ContainerId,
}

impl<'a> ProcBodyAnalysisContext<'a> {
    /// Creates an explicit lexical module context for procedure body analysis.
    #[must_use]
    pub fn new(
        decl_table: &'a DeclTable,
        module: &'a ModuleKey,
        module_id: ModuleId,
        container: ContainerId,
    ) -> Self {
        Self {
            decl_table,
            module,
            module_id,
            lexical_container: container,
            container,
        }
    }

    /// Selects the source container used for unqualified lexical lookup while
    /// retaining the generated owning container for `@This`.
    #[must_use]
    pub fn with_lexical_container(mut self, container: ContainerId) -> Self {
        self.lexical_container = container;
        self
    }
}

pub(super) fn provenance_analysis_context<'a>(
    provenance: &'a Provenance,
    origin_container: ContainerId,
    local_module: &'a ModuleKey,
    local_module_id: ModuleId,
    local_decl_table: &'a DeclTable,
    module_registry: &'a ModuleRegistry,
) -> Option<ProcBodyAnalysisContext<'a>> {
    let lexical_container = provenance.origin_container_id.unwrap_or(origin_container);
    let (module, decl_table) = if provenance.origin_module_id == local_module_id {
        (local_module, local_decl_table)
    } else {
        let module_info = module_registry.get_by_module_id(provenance.origin_module_id)?;
        (&module_info.module_key, &module_info.decls)
    };
    Some(ProcBodyAnalysisContext {
        decl_table,
        module,
        module_id: provenance.origin_module_id,
        lexical_container,
        container: origin_container,
    })
}

pub(super) fn generated_analysis_context<'a>(
    generated: &'a GeneratedProcSyntax<'a>,
    origin_container: ContainerId,
    local_module: &'a ModuleKey,
    local_module_id: ModuleId,
    local_decl_table: &'a DeclTable,
    module_registry: &'a ModuleRegistry,
) -> Option<ProcBodyAnalysisContext<'a>> {
    provenance_analysis_context(
        generated.provenance,
        origin_container,
        local_module,
        local_module_id,
        local_decl_table,
        module_registry,
    )
}

pub(super) fn generated_syntax_maps(elaborated: &ElaboratedModule) -> GeneratedSyntaxMaps<'_> {
    let mut maps = GeneratedSyntaxMaps {
        structs: DeclIdMap::new(),
        procs: DeclIdMap::new(),
        consts: DeclIdMap::new(),
    };
    for decl in &elaborated.generated_decls {
        match (&decl.head, &decl.syntax) {
            (DeclHead::Struct(head), _) => {
                maps.structs.insert(head.decl_id, &decl.provenance);
            }
            (DeclHead::Const(head), Some(GeneratedDeclSyntax::Const(syntax))) => {
                maps.consts.insert(head.decl_id, syntax);
            }
            (DeclHead::Proc(head), Some(GeneratedDeclSyntax::Proc(syntax))) => {
                maps.procs.insert(
                    head.decl_id,
                    GeneratedProcSyntax {
                        syntax,
                        provenance: &decl.provenance,
                    },
                );
            }
            _ => {}
        }
    }
    maps
}

struct SourceSyntaxMapCollector<'syntax, 'table> {
    container_id: ContainerId,
    decl_table: &'table DeclTable,
    procs: DeclIdMap<&'syntax syntax::ProcSyntax>,
    consts: DeclIdMap<&'syntax syntax::ConstSyntax>,
    diagnostics: Vec<Diagnostic>,
}

impl<'syntax> SyntaxVisitor<'syntax> for SourceSyntaxMapCollector<'syntax, '_> {
    // Declarations embedded in type expressions are registered during instantiation.
    fn visit_type(&mut self, _: &'syntax syntax::TypeSyntax) {}

    fn visit_item(&mut self, item: &'syntax syntax::ItemSyntax) {
        if let syntax::ItemSyntax::Struct(item) = item {
            let Some(decl) = self
                .decl_table
                .resolve_member(self.container_id, &item.name)
            else {
                self.diagnostics
                    .push(Diagnostic::declaration_syntax_not_registered(
                        "struct",
                        &item.name,
                        Some(item.name_span),
                    ));
                return;
            };
            let parent_container = self.container_id;
            self.container_id = decl.container_id;
            for member in &item.members {
                self.visit_struct_member(member);
            }
            self.container_id = parent_container;
        } else {
            walk_item(self, item);
        }
    }

    fn visit_proc(&mut self, proc: &'syntax syntax::ProcSyntax) {
        let Some(decl) = self
            .decl_table
            .resolve_member(self.container_id, &proc.name)
        else {
            self.diagnostics
                .push(Diagnostic::declaration_syntax_not_registered(
                    "proc",
                    &proc.name,
                    Some(proc.name_span),
                ));
            return;
        };
        self.procs.insert(decl.decl_id, proc);
    }

    fn visit_const(&mut self, item: &'syntax syntax::ConstSyntax) {
        let Some(decl) = self
            .decl_table
            .resolve_member(self.container_id, &item.name)
        else {
            self.diagnostics
                .push(Diagnostic::declaration_syntax_not_registered(
                    "const",
                    &item.name,
                    Some(item.name_span),
                ));
            return;
        };
        self.consts.insert(decl.decl_id, item);
    }
}

pub(super) struct DeclIdMap<T> {
    entries: Vec<Option<T>>,
}

impl<T> DeclIdMap<T> {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn insert(&mut self, decl_id: DeclId, value: T) {
        let index = decl_id.0 as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        self.entries[index] = Some(value);
    }

    pub(super) fn get(&self, decl_id: DeclId) -> Option<&T> {
        self.entries.get(decl_id.0 as usize)?.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use ysa_diagnostics::DiagnosticKind;

    use super::{DeclTable, collect_source_syntax_maps};

    #[test]
    fn missing_decl_registration_is_a_located_diagnostic() {
        let parsed = ysa_syntax::parse("value :: proc() void {}");
        assert!(parsed.diagnostics.is_empty());

        let maps = collect_source_syntax_maps(&parsed.module, &DeclTable::default());

        assert_eq!(maps.diagnostics.len(), 1);
        assert_eq!(maps.diagnostics[0].span.map(|span| span.start), Some(0));
        assert!(matches!(
            &maps.diagnostics[0].kind,
            DiagnosticKind::DeclarationSyntaxNotRegistered {
                declaration_kind,
                name,
            } if declaration_kind == "proc" && name == "value"
        ));
    }
}
