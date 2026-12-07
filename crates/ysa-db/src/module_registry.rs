//! Imported module summaries and aggregate layout composition.

use std::sync::Arc;

use ysa_sema::{ModuleRegistry, StructTable, source_module_info_with_imports};

use super::{Db, SourceProgram, imported_source_programs_recursive, typed_module_query};

#[salsa::tracked]
pub(super) fn source_module_info_query(
    db: &dyn Db,
    source: SourceProgram,
) -> Arc<ysa_sema::ModuleInfo> {
    let typed = typed_module_query(db, source);
    let imported_registry = imported_module_registry_query(db, source);
    let mut imported_structs = StructTable::default();
    imported_structs.extend_from_module_registry(&imported_registry);
    Arc::new(source_module_info_with_imports(
        &typed.module,
        &imported_structs,
    ))
}

#[salsa::tracked]
pub(super) fn imported_module_registry_query(
    db: &dyn Db,
    source: SourceProgram,
) -> Arc<ModuleRegistry> {
    let mut registry = ModuleRegistry::new(Arc::clone(db.module_roots()));
    for import_source in imported_source_programs_recursive(db, source) {
        registry.insert_shared(source_module_info_query(db, import_source));
    }
    Arc::new(registry)
}
