//! Immutable module tables and procedure inputs with separate query dependencies.

use crate::{
    Db, SourceProgram, elaborated_module_query, imported_module_registry_query,
    proc_syntax_for_head, source::parse_query, typed_module_query,
};
use std::sync::Arc;
use ysa_sema::{
    Decl, DeclHead, DeclTable, ModuleRegistry, ProcHead, StructTable, source_module_decl_table,
    struct_table_from_decls_with_imports,
};
use ysa_syntax::ProcSyntax;

#[derive(PartialEq, Eq)]
pub(super) struct ModuleContext {
    pub(super) declarations: DeclTable,
    pub(super) structs: StructTable,
    pub(super) heads: Vec<DeclHead>,
    pub(super) imports: Arc<ModuleRegistry>,
}

#[salsa::tracked]
pub(super) fn module_context_query(db: &dyn Db, source: SourceProgram) -> Arc<ModuleContext> {
    let typed = typed_module_query(db, source);
    let imports = imported_module_registry_query(db, source);
    let mut imported_structs = StructTable::default();
    imported_structs.extend_from_module_registry(&imports);
    let mut structs =
        struct_table_from_decls_with_imports(typed.module.decls.iter(), &imported_structs);
    structs.extend_from(&imported_structs);
    Arc::new(ModuleContext {
        declarations: source_module_decl_table(&typed.module),
        structs,
        heads: typed.module.decl_heads(),
        imports,
    })
}

#[derive(PartialEq, Eq)]
pub(super) struct ProcedureInput {
    pub(super) head: ProcHead,
    pub(super) syntax: Option<Arc<ProcSyntax>>,
    pub(super) module_id: ysa_sema::ModuleId,
}

#[salsa::tracked]
pub(super) fn procedure_input_query(
    db: &dyn Db,
    source: SourceProgram,
    proc_index: u32,
) -> Arc<Option<ProcedureInput>> {
    let typed = typed_module_query(db, source);
    let Some(Decl::Proc(proc)) = typed.module.decls.get(proc_index as usize) else {
        return Arc::new(None);
    };
    let head = ProcHead::from(proc.as_ref());
    let parsed = parse_query(db, source);
    let elaborated = elaborated_module_query(db, source);
    let syntax = proc_syntax_for_head(&parsed.module, &elaborated.module, &head)
        .map(|syntax| Arc::new(syntax.clone()));
    Arc::new(Some(ProcedureInput {
        head,
        syntax,
        module_id: typed.module.module_id,
    }))
}
