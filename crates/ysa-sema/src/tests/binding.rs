use super::helpers::*;
use crate::*;

#[test]
fn allows_field_assignment_through_mutable_struct_root() {
    let source = r"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc () {
                pair : mut Pair = Pair.{
                    left: 1,
                    right: 2,
                }
                pair.left = 3
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let struct_table = collect_struct_table_from_heads(heads.iter());
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let ysa_syntax::ItemSyntax::Proc(proc_syntax) = &parsed.module.items[1] else {
        panic!("expected proc syntax");
    };
    let decl_table = collect_decl_table(&heads, standalone_source_module_id());
    let module_registry = builtin_module_registry();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &heads,
        module_registry.next_module_id(),
        &module_registry,
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn non_reassignable_bindings_suggest_reassignable_binding_syntax() {
    let source = r"
            main :: proc () i32 {
                value : i32 : 1
                value = 7
                return value
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| {
            matches!(
                &diag.kind,
                DiagnosticKind::InvalidAssignmentTarget {
                    root,
                    reason: AssignmentTargetReason::NonReassignableRoot,
                } if root == "value" && diag.span.is_some()
            )
        }),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn reassignable_typed_bindings_do_not_allow_field_assignment() {
    let source = r"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc () {
                pair : Pair = Pair.{
                    left: 1,
                    right: 2,
                }
                pair.left = 3
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| matches!(
            &diag.kind,
            DiagnosticKind::InvalidAssignmentTarget {
                root,
                reason: AssignmentTargetReason::NonMutableRoot,
            } if root == "pair" && diag.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn reassignable_typed_bindings_allow_root_assignment() {
    let source = r"
            main :: proc () i32 {
                value : i32 = 1
                value = 7
                return value
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_field_assignment_through_immutable_pointer_to_struct() {
    let source = r"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc () {
                pair : mut Pair = Pair.{
                    left: 1,
                    right: 2,
                }
                ptr : ^Pair : ^pair
                ptr^.left = 3
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let struct_table = collect_struct_table_from_heads(heads.iter());
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let ysa_syntax::ItemSyntax::Proc(proc_syntax) = &parsed.module.items[1] else {
        panic!("expected proc syntax");
    };
    let decl_table = collect_decl_table(&heads, standalone_source_module_id());
    let module_registry = builtin_module_registry();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &heads,
        module_registry.next_module_id(),
        &module_registry,
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("use a `mut` pointer, slice, or unknown-length array view")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_assignment_to_tag_variant_field_projection() {
    let source = r"
            Answer :: tag {
                empty : void,
                int : i32,
            }

            main :: proc () {
                answer : Answer = Answer.int{1}
                answer.int = 2
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let struct_table = collect_struct_table_from_heads(heads.iter());
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let ysa_syntax::ItemSyntax::Proc(proc_syntax) = &parsed.module.items[1] else {
        panic!("expected proc syntax");
    };
    let decl_table = collect_decl_table(&heads, standalone_source_module_id());
    let module_registry = builtin_module_registry();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &heads,
        module_registry.next_module_id(),
        &module_registry,
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("tag `Answer` has no value field `int`")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn analyzes_for_range_and_slice_bindings() {
    let source = r#"
            main :: proc(args: []string) u64 {
                total : i64 = 0
                for 0..<5 |index| {
                    total = total + index
                }
                count : u64 = 0
                for args |item| {
                    match item {
                        "x" => {
                            count = count + 1
                        }
                        _ => {
                        }
                    }
                }
                for args |index, item| {
                    count = index + 1
                }
                return count
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };

    let Stmt::For(range_for) = &main.body.statements[1] else {
        panic!("expected range for");
    };
    assert!(matches!(
        range_for.source,
        ForSource::Range {
            inclusive: false,
            ref ty,
            ..
        } if *ty == Type::I64
    ));
    assert_eq!(range_for.bindings.len(), 1);
    assert_eq!(range_for.bindings[0].ty, Type::I64);

    let Stmt::For(slice_item_for) = &main.body.statements[3] else {
        panic!("expected slice item for");
    };
    assert!(matches!(
        slice_item_for.source,
        ForSource::Slice {
            ref element_ty,
            ..
        } if *element_ty == Type::String
    ));
    assert_eq!(slice_item_for.bindings.len(), 1);
    assert_eq!(slice_item_for.bindings[0].ty, Type::String);

    let Stmt::For(slice_index_for) = &main.body.statements[4] else {
        panic!("expected slice index for");
    };
    assert_eq!(slice_index_for.bindings.len(), 2);
    assert_eq!(slice_index_for.bindings[0].ty, Type::U64);
    assert_eq!(slice_index_for.bindings[1].ty, Type::String);
}
