use super::{Database, RequiredOption};
use std::sync::Arc;
use ysa_midend::effects::RuntimeEffect;
use ysa_mir::FunctionId;

#[test]
fn runtime_effects_follow_imports_and_invalidate_after_edits() {
    let root = r#"
        helper :: @import("./helper.ysa")
        main :: proc() i32 {
            value : mut i32 = 0
            helper.visit(^value)
            return value
        }
    "#;
    let helper = "pub visit :: proc(value: ^mut i32) void { value^ = value^ + 1 }";
    let mut db = Database::new();
    let root_id = db.insert_source("src/main.ysa", root);
    let helper_id = db.insert_source("src/helper.ysa", helper);
    let result = db.runtime_effects(root_id);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let effects = result.value.as_ref().required();
    let mir = db.mir(root_id).value.required();
    let main = FunctionId(
        u32::try_from(
            mir.functions
                .iter()
                .position(|function| function.name == "main")
                .required(),
        )
        .required(),
    );
    let trace = effects
        .trace(main, RuntimeEffect::ReferenceWrite)
        .required();
    assert_eq!(trace.calls.len(), 1);
    assert_eq!(
        mir.functions[trace.operation.function.0 as usize]
            .canonical_path
            .module
            .display(),
        "src/helper.ysa"
    );
    assert_eq!(
        trace.operation.span.start,
        helper.find("value^ =").required()
    );
    assert!(Arc::ptr_eq(&result, &db.runtime_effects(root_id)));

    db.update_source(
        helper_id,
        "pub visit :: proc(value: ^mut i32) void { _ = value }",
    );
    let updated = db.runtime_effects(root_id);
    assert!(updated.diagnostics.is_empty(), "{:?}", updated.diagnostics);
    assert!(!Arc::ptr_eq(&result, &updated));
    assert!(
        updated
            .value
            .as_ref()
            .required()
            .functions
            .iter()
            .all(|summary| !summary.transitive.contains(RuntimeEffect::ReferenceWrite))
    );

    db.update_source(
        helper_id,
        "pub visit :: proc(value: ^mut i32) void { missing() }",
    );
    let invalid = db.runtime_effects(root_id);
    assert!(invalid.value.is_none());
    assert!(
        invalid
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.span.is_some()
                && diagnostic.source_path.as_deref() == Some("src/helper.ysa"))
    );
}

#[test]
fn runtime_effects_include_imported_generated_methods() {
    let mut db = Database::new();
    let root = db.insert_source(
        "src/main.ysa",
        r#"
        helper :: @import("./helper.ysa")
        main :: proc() i32 {
            item : helper.Box(i32) = helper.Box(i32).{value: 9}
            item.check()
            return 0
        }
    "#,
    );
    let helper = "pub Box :: comptime proc(T: type) type {\n return struct {\n value: T,\n check :: proc(self: @This()) void { @assert(self.value == 0) }\n }\n}";
    db.insert_source("src/helper.ysa", helper);
    let result = db.runtime_effects(root);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let effects = result.value.as_ref().required();
    let mir = db.mir(root).value.required();
    let main = FunctionId(
        u32::try_from(
            mir.functions
                .iter()
                .position(|function| function.name == "main")
                .required(),
        )
        .required(),
    );
    let trace = effects.trace(main, RuntimeEffect::Assertion).required();
    assert_eq!(
        trace.operation.span.start,
        helper.find("@assert").required()
    );
    let procedure = &mir.functions[trace.operation.function.0 as usize];
    let graph = crate::program_graph_query(&db, db.lookup_source(root));
    let source = graph
        .procedure_sources
        .get(&procedure.canonical_path)
        .required();
    assert_eq!(source.path(&db), "src/helper.ysa");
}

#[test]
fn runtime_effects_track_the_selected_test() {
    let mut db = Database::new();
    let source = db.insert_source(
        "tests/checks.ysa",
        "test \"assertion\" { @assert(false) }\ntest \"plain\" {}\n",
    );
    db.set_test_entry(source, "assertion".to_owned());
    let asserted = db.runtime_effects(source);
    assert!(
        asserted.diagnostics.is_empty(),
        "{:?}",
        asserted.diagnostics
    );
    assert!(
        asserted
            .value
            .as_ref()
            .required()
            .functions
            .iter()
            .any(|summary| summary.transitive.contains(RuntimeEffect::Assertion))
    );
    db.set_test_entry(source, "plain".to_owned());
    let plain = db.runtime_effects(source);
    assert!(plain.diagnostics.is_empty(), "{:?}", plain.diagnostics);
    assert!(
        plain
            .value
            .as_ref()
            .required()
            .functions
            .iter()
            .all(|summary| !summary.transitive.contains(RuntimeEffect::Assertion))
    );
}
