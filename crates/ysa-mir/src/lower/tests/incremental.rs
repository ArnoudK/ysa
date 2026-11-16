use super::Required;
use crate::prepare_mir_lowering;
use ysa_sema::{SemanticModule, analyze};
use ysa_syntax::parse;

fn checked_module(source: &str) -> SemanticModule {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    analyzed.module
}

#[test]
fn lowering_context_tracks_layout_signatures_and_function_order() {
    let source = "S :: struct { value: i32 }\nleaf :: proc(value: i32) i32 { return value }\nmain :: proc() i32 { return leaf(1) }";
    let original = checked_module(source);
    let (before, _) = prepare_mir_lowering(&original, []).required();
    for edited in [
        checked_module(&source.replacen("value: i32", "value: i64", 1)),
        checked_module(&source.replace("i32", "i64")),
    ] {
        let (after, _) = prepare_mir_lowering(&edited, []).required();
        assert_ne!(before, after);
    }
    let mut reordered = original.clone();
    reordered.decls.swap(1, 2);
    let (after, _) = prepare_mir_lowering(&reordered, []).required();
    assert_ne!(before, after);
}

#[test]
fn lowering_context_tracks_transitive_gc_requirements() {
    let original = checked_module("leaf :: proc() {}\nmain :: proc() { leaf() }");
    let edited = checked_module("leaf :: proc() { @withGC() }\nmain :: proc() { leaf() }");
    let (before, _) = prepare_mir_lowering(&original, []).required();
    let (after, inputs) = prepare_mir_lowering(&edited, []).required();
    assert_ne!(before, after);
    assert!(after.lower_procedure(&inputs[1]).required().gc_enabled);
}
