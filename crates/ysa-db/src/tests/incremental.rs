use super::{Database, RequiredOption};
use crate::{
    mir_lowering::lowered_procedure_query, proc_body_query, semantic_context::module_context_query,
};
use std::sync::Arc;

#[test]
fn cached_artifacts_share_ownership_and_body_edits_reuse_unaffected_procedures() {
    let source =
        "leaf :: proc(value: i32) i32 { return value +% 1 }\nmain :: proc() i32 { return leaf(1) }";
    let (mut db, id) = Database::from_source("incremental.ysa", source).required();
    let input = db.lookup_source(id);
    let syntax = db.parse(id).value;
    assert!(Arc::ptr_eq(&syntax, &db.parse(id).value));
    let before = db.mir(id);
    assert!(before.diagnostics.is_empty(), "{:?}", before.diagnostics);
    let before = before.value.required();
    assert!(Arc::ptr_eq(&before, &db.mir(id).value.required()));
    let context = module_context_query(&db, input);
    let main_body = proc_body_query(&db, input, 1);
    let leaf_lowered = lowered_procedure_query(&db, input, 0);
    let main_lowered = lowered_procedure_query(&db, input, 1);

    db.update_source(id, source.replace("+% 1", "+% 2"));
    let after = db.mir(id);
    assert!(after.diagnostics.is_empty(), "{:?}", after.diagnostics);
    let after = after.value.required();
    assert!(!Arc::ptr_eq(&before, &after));
    assert!(Arc::ptr_eq(&context, &module_context_query(&db, input)));
    assert!(Arc::ptr_eq(&main_body, &proc_body_query(&db, input, 1)));
    assert!(Arc::ptr_eq(
        &main_lowered,
        &lowered_procedure_query(&db, input, 1)
    ));
    assert!(!Arc::ptr_eq(
        &leaf_lowered,
        &lowered_procedure_query(&db, input, 0)
    ));
    assert_eq!(syntax.source.as_ref(), source);
    assert_eq!(
        before.functions[0].source.as_ref().required().text.as_str(),
        source
    );
    assert_eq!(
        after.functions[0].source.as_ref().required().text.as_str(),
        source.replace("+% 1", "+% 2")
    );
}

#[test]
fn imported_signature_changes_invalidate_context_and_report_original_source() {
    let mut db = Database::new();
    let main = db.insert_source(
        "src/main.ysa",
        "lib :: @import(\"./lib.ysa\")\nmain :: proc() i32 { return lib.read(1) }",
    );
    let library = db.insert_source(
        "src/lib.ysa",
        "pub read :: proc(value: i32) i32 { return value }",
    );
    assert!(db.mir_diagnostics(main).is_empty());
    let source = db.lookup_source(main);
    let before = module_context_query(&db, source);
    db.update_source(library, "pub read :: proc(value: bool) i32 { return 0 }");
    let diagnostics = db.mir_diagnostics(main);
    assert!(!diagnostics.is_empty());
    assert!(
        diagnostics
            .iter()
            .any(
                |diagnostic| diagnostic.source_path.as_deref() == Some("src/main.ysa")
                    && diagnostic.span.is_some()
            )
    );
    assert!(!Arc::ptr_eq(&before, &module_context_query(&db, source)));
}

#[test]
fn incremental_lowering_matches_fresh_lowering_after_dependency_changes() {
    let main = "lib :: @import(\"./lib.ysa\")\nmain :: proc(item: lib.Item) i32 { return lib.read(item) +% other() }\nother :: proc() i32 { return 3 }";
    let library =
        "pub Item :: struct { value: i32 }\npub read :: proc(item: Item) i32 { return item.value }";
    let mut db = Database::new();
    let root = db.insert_source("src/main.ysa", main);
    let dependency = db.insert_source("src/lib.ysa", library);
    assert!(db.mir(root).diagnostics.is_empty());

    for (main, library) in [
        (main.to_owned(), library.replace("item.value }", "item.value +% 1 }")),
        (main.to_owned(), library.replace("{ value: i32 }", "{ prefix: i64, value: i32 }")),
        (
            main.to_owned(),
            "pub read :: proc(item: Item) i32 { return item.value }\npub Item :: struct { value: i32 }".to_owned(),
        ),
        (
            "lib :: @import(\"./lib.ysa\")\nother :: proc() i32 { return 3 }\nmain :: proc(item: lib.Item) i32 { return lib.read(item) +% other() }".to_owned(),
            library.to_owned(),
        ),
    ] {
        db.update_source(root, main.clone());
        db.update_source(dependency, library.clone());
        let cached = db.mir(root);
        assert!(cached.diagnostics.is_empty(), "{:?}", cached.diagnostics);

        let mut fresh = Database::new();
        let fresh_root = fresh.insert_source("src/main.ysa", main);
        fresh.insert_source("src/lib.ysa", library);
        let rebuilt = fresh.mir(fresh_root);
        assert!(rebuilt.diagnostics.is_empty(), "{:?}", rebuilt.diagnostics);
        assert_eq!(cached.value.required(), rebuilt.value.required());
    }
}
