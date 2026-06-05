
use std::sync::Arc;

use ysa_diagnostics::{Severity, Span};
use ysa_sema::{CanonicalPath, Decl, ModuleKey, Type, Value, standard_library_source_path};

use super::{
    Database, DefinitionLocation, HoverInfo, LspWorkspace, program_graph_query,
    reachable_typed_modules_query,
};

#[test]
fn exposes_parse_sema_and_mir_queries() {
    let source = r#"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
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
            main :: proc () i64 {
                value :: 1
                return value
            }
        "#;
    let bad = r#"
            main :: proc () i64 {
                value :: true
                return value
            }
        "#;

    let (mut db, source_id) = Database::from_source("<test>", good);
    assert!(db.diagnostics(source_id).is_empty());

    db.update_source(source_id, bad);
    let diagnostics = db.mir(source_id).diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("Return type mismatch.")),
        "{diagnostics:?}"
    );
}

#[test]
fn lsp_workspace_updates_open_document_diagnostics() {
    let good = r#"
            main :: proc () i64 {
                value :: 1
                return value
            }
        "#;
    let bad = r#"
            main :: proc () i64 {
                value :: true
                return value
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    let source_id = workspace.open_document(path, bad);
    let diagnostics = workspace.mir_diagnostics(path).unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("Return type mismatch.")),
        "{diagnostics:?}"
    );

    let changed_source_id = workspace.change_document(path, good);
    assert_eq!(changed_source_id, source_id);
    let diagnostics = workspace.mir_diagnostics(path).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn lsp_workspace_preserves_source_locations_for_diagnostics() {
    let source = r#"
            main :: proc () i64 {
                value :: true
                return value
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let diagnostics = workspace.located_mir_diagnostics(path).unwrap();
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
        .unwrap();
    let range = diagnostic.range.as_ref().unwrap();

    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(range.start.line, 4);
    assert_eq!(range.start.column, 24);
    assert_eq!(
        diagnostic.span,
        Some(Span::new(
            source.rfind("value").unwrap(),
            source.rfind("value").unwrap() + "value".len()
        ))
    );
}

#[test]
fn lsp_workspace_queries_hover_and_definition_from_open_document() {
    let source = r#"
            ; proc note
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let value_use = source.rfind("value").unwrap();
    let value_def = source.find("value ::").unwrap();

    assert_eq!(
        workspace.hover_at(path, value_use),
        Some(HoverInfo {
            ty: "i64".to_string(),
            value: None,
            note: Some("value note".to_string()),
            definition: Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath(path.to_string().into()),
                source_path: Some(path.to_string()),
                span: Span::new(value_def, value_def + "value".len()),
            }),
        })
    );
    assert_eq!(
        workspace.definition_at(path, value_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath(path.to_string().into()),
            source_path: Some(path.to_string()),
            span: Span::new(value_def, value_def + "value".len()),
        })
    );
}

#[test]
fn lsp_workspace_hovers_specialized_generic_call_result() {
    let source = r#"
            first :: proc(T: type, items: []T) T {
                return items[0]
            }

            main :: proc(values: []i32) i32 {
                picked :: first(i32, values)
                return picked
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let call_use = source.find("first(i32, values)").unwrap();

    assert_eq!(workspace.hover_at(path, call_use).unwrap().ty, "i32");
    assert_eq!(
        workspace.definition_at(path, call_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath(path.to_string().into()),
            source_path: Some(path.to_string()),
            span: Span::new(
                source.find("first :: proc").unwrap(),
                source.find("first :: proc").unwrap() + "first".len()
            ),
        })
    );
}

#[test]
fn lsp_workspace_hover_includes_compile_time_known_value() {
    let source = r#"
            main :: proc() i32 {
                value :: 42
                return value
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let value_use = source.rfind("value").unwrap();
    let hover = workspace.hover_at(path, value_use).unwrap();

    assert_eq!(hover.ty, "i32");
    assert_eq!(hover.value, Some("42".to_string()));
}

#[test]
fn lsp_workspace_finds_definition_through_imports() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
    let math = r#"
            answer :: proc() i32 {
                return 42
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", main);
    workspace.open_document("src/math.ysa", math);
    let member_use = main.find("answer()").unwrap();
    let answer_def = math.find("answer ::").unwrap();

    assert_eq!(
        workspace.definition_at("src/main.ysa", member_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath("src/math.ysa".to_string().into()),
            source_path: Some("src/math.ysa".to_string()),
            span: Span::new(answer_def, answer_def + "answer".len()),
        })
    );
}

#[test]
fn lsp_workspace_invalidates_open_documents_when_import_appears_later() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
    let math = r#"
            answer :: proc() i32 {
                return 42
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", main);
    let diagnostics = workspace.mir_diagnostics("src/main.ysa").unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("has no member `answer`")),
        "{diagnostics:?}"
    );

    workspace.open_document("src/math.ysa", math);
    let diagnostics = workspace.mir_diagnostics("src/main.ysa").unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn lsp_workspace_handles_incomplete_proc_without_panicking() {
    let source = r#"
            main :: proc() i32 {
                value ::
                return value
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);

    let diagnostics = workspace.located_diagnostics("src/main.ysa").unwrap();
    assert!(!diagnostics.is_empty(), "{diagnostics:?}");

    let offset = source.rfind("value").unwrap() + "value".len();
    let _ = workspace.hover_at("src/main.ysa", offset);
    let completions = workspace.completions_at("src/main.ysa", offset);
    assert!(completions.iter().all(|item| !item.label.is_empty()));
}

#[test]
fn lsp_workspace_handles_incomplete_nested_const_without_panicking() {
    let source = r#"
            Box :: struct {
                value ::
            }

            main :: proc() i32 {
                return 0
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);

    let diagnostics = workspace.located_diagnostics("src/main.ysa").unwrap();
    assert!(!diagnostics.is_empty(), "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.range.is_some())
    );

    let offset = source.find("value").unwrap() + "value".len();
    let _ = workspace.hover_at("src/main.ysa", offset);
    let completions = workspace.completions_at("src/main.ysa", offset);
    assert!(completions.iter().all(|item| !item.label.is_empty()));
}

#[test]
fn lsp_workspace_handles_incomplete_comptime_type_call_without_panicking() {
    let source = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    value : T,
                }
            }

            main :: proc(value: Pair() i32 {
                return value.value
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);

    let diagnostics = workspace.located_diagnostics("src/main.ysa").unwrap();
    assert!(!diagnostics.is_empty(), "{diagnostics:?}");
    let offset = source.find("value.value").unwrap() + "value.".len();
    let _ = workspace.hover_at("src/main.ysa", offset);
    let _ = workspace.completions_at("src/main.ysa", offset);
}

#[test]
fn lsp_workspace_keeps_local_completion_with_unresolved_names() {
    let source = r#"
            main :: proc(input: i32) i32 {
                value :: missing_name
                return in
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);

    let offset = source.rfind("in").unwrap() + "in".len();
    let completions = workspace.completions_at("src/main.ysa", offset);
    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["input"]
    );
}

#[test]
fn lsp_workspace_completes_imported_module_members() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
    let math = r#"
            answer :: proc() i32 {
                return 42
            }

            amount :: 3
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", main);
    workspace.open_document("src/math.ysa", math);
    let offset = main.rfind("math.").unwrap() + "math.".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["amount", "answer"]
    );
}

#[test]
fn lsp_workspace_filters_imported_module_member_completions_by_prefix() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
    let math = r#"
            answer :: proc() i32 {
                return 42
            }

            amount :: 3
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", main);
    workspace.open_document("src/math.ysa", math);
    let offset = main.rfind("math.an").unwrap() + "math.an".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["answer"]
    );
}

#[test]
fn lsp_workspace_completes_struct_fields() {
    let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc(pair: Pair) i32 {
                return pair.left
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind("pair.").unwrap() + "pair.".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["left", "right"]
    );
}

#[test]
fn lsp_workspace_completes_tag_variants() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                return Answer.yes{42}
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind("Answer.").unwrap() + "Answer.".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["no", "yes"]
    );
}

#[test]
fn lsp_workspace_completes_inferred_tag_variants_for_binding_type() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                value : Answer = .ye
                return value
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind(".ye").unwrap() + ".ye".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec![".yes"]
    );
}

#[test]
fn lsp_workspace_completes_inferred_tag_variants_for_return_type() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                return .n
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind(".n").unwrap() + ".n".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec![".no"]
    );
}

#[test]
fn lsp_workspace_completes_inferred_tag_variants_for_assignment_value() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                value : Answer = Answer.no
                value = .ye
                return value
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind(".ye").unwrap() + ".ye".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec![".yes"]
    );
}

#[test]
fn lsp_workspace_completes_inferred_tag_variants_for_call_argument() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            take :: proc(answer: Answer) Answer {
                return answer
            }

            main :: proc() Answer {
                return take(.ye)
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind(".ye").unwrap() + ".ye".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec![".yes"]
    );
}

#[test]
fn lsp_workspace_completes_inferred_tag_variants_for_struct_field_value() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            Box :: struct {
                answer : Answer,
            }

            main :: proc() Box {
                return Box.{ answer: .ye }
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind(".ye").unwrap() + ".ye".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec![".yes"]
    );
}

#[test]
fn lsp_workspace_completes_inferred_tag_variants_for_match_pattern() {
    let source = r#"
            Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc(value: Answer) i32 {
                match value {
                    .ye => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind(".ye").unwrap() + ".ye".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec![".yes"]
    );
}

#[test]
fn lsp_workspace_completes_local_bindings_and_params() {
    let source = r#"
            main :: proc(input: i32) i32 {
                inner :: 2
                return in
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind("in").unwrap() + "in".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["inner", "input"]
    );
}

#[test]
fn lsp_workspace_completes_builtin_names() {
    let source = r#"
            main :: proc() i32 {
                target :: @tar
                return 0
            }
        "#;

    let mut workspace = LspWorkspace::new();
    workspace.open_document("src/main.ysa", source);
    let offset = source.find("@tar").unwrap() + "@tar".len();
    let completions = workspace.completions_at("src/main.ysa", offset);

    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["@target"]
    );
}

#[test]
fn lsp_workspace_hovers_generated_type_members() {
    let source = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            make_pair :: proc() Pair(i32) {
                return Pair(i32).{
                    left: 20,
                    right: 22,
                }
            }

            main :: proc() i32 {
                pair : Pair(i32) = make_pair()
                return pair.left
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let member_use = source.find("pair.left").unwrap() + "pair.".len();

    assert_eq!(workspace.hover_at(path, member_use).unwrap().ty, "i32");
}

#[test]
fn lsp_workspace_definition_for_generated_type_points_to_type_call() {
    let source = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            main :: proc(pair: Pair(i32)) i32 {
                return pair.left
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let type_use = source.find("Pair(i32)").unwrap();

    assert_eq!(
        workspace.definition_at(path, type_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath(path.to_string().into()),
            source_path: Some(path.to_string()),
            span: Span::new(type_use, type_use + "Pair(i32)".len()),
        })
    );
}

#[test]
fn lsp_workspace_definition_for_generated_member_points_to_type_call() {
    let source = r#"
            Box :: comptime proc(T: type) type {
                return struct {
                    value : T,

                    get :: proc(self: Box(T)) T {
                        return self.value
                    }
                }
            }

            main :: proc(box: Box(i32)) i32 {
                return box.get()
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    workspace.open_document(path, source);
    let type_call = source.rfind("Box(i32)").unwrap();
    let member_use = source.rfind("get").unwrap();

    assert_eq!(
        workspace.definition_at(path, member_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath(path.to_string().into()),
            source_path: Some(path.to_string()),
            span: Span::new(type_call, type_call + "Box(i32)".len()),
        })
    );
}

#[test]
fn lsp_workspace_close_removes_only_editor_state() {
    let source = r#"
            main :: proc () i64 {
                return 1
            }
        "#;
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new();
    let source_id = workspace.open_document(path, source);

    assert_eq!(workspace.close_document(path), Some(source_id));
    assert_eq!(workspace.source_id_for_path(path), Some(source_id));
    assert!(workspace.diagnostics(path).unwrap().is_empty());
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
    let diagnostics = db.mir(source_id).diagnostics;
    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("cannot take the address of a non-place expression")),
        "{diagnostics:?}"
    );
    let _ = db.mir(source_id);
}

#[test]
fn header_diagnostics_do_not_analyze_proc_bodies() {
    let source = r#"
            main :: proc() i32 {
                return true
            }
        "#;

    let (db, source_id) = Database::from_source("<test>", source);
    let diagnostics = db.diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let diagnostics = db.mir(source_id).diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("Return type mismatch.")),
        "{diagnostics:?}"
    );
}

#[test]
fn mir_only_lowers_and_checks_reachable_proc_bodies() {
    let source = r#"
            main :: proc() i32 {
                return 1
            }

            unused :: proc() i32 {
                return true
            }
        "#;

    let (db, source_id) = Database::from_source("<test>", source);
    let result = db.mir(source_id);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(result.value.functions.len(), 1);
    assert_eq!(result.value.functions[0].name, "main");
}

#[test]
fn mir_reports_reachable_imported_body_diagnostics() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.bad()
            }
        "#;
    let math = r#"
            bad :: proc() i32 {
                return true
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.mir(main_id).diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("Return type mismatch.")),
        "{diagnostics:?}"
    );
}

#[test]
fn mir_analyzes_imported_bodies_with_resolved_header_types() {
    let main = r#"
            io :: @import("./io.ysa")
            file :: @import("./file.ysa")

            main :: proc() u8 {
                io_value : io.Io = io.Io.{
                    canceled: false,
                }
                item : file.File = file.File.{}
                return item.run(io_value)
            }
        "#;
    let io = r#"
            Io :: struct {
                canceled : bool,

                cancel_requested :: proc(self: Io) bool {
                    return self.canceled
                }
            }
        "#;
    let file = r#"
            io :: @import("./io.ysa")

            File :: struct {
                run :: proc(self: File, io_value: io.Io) u8 {
                    match io_value.cancel_requested() {
                        true => {
                            return 1
                        }
                        false => {
                            return 2
                        }
                    }
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/io.ysa", io);
    db.insert_source("src/file.ysa", file);

    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn mir_lowers_reachable_imported_proc_bodies() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.add_one(41)
            }
        "#;
    let math = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let result = db.mir(main_id);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let names = result
        .value
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, vec!["main", "add_one"]);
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
    let diagnostics = db.mir(source_id).diagnostics;
    assert!(
        diagnostics.iter().any(|diag| diag
            .message
            .contains("cannot dereference nullable pointer; handle `?T` with `match` first")),
        "{diagnostics:?}"
    );
    let _ = db.mir(source_id);
}

#[test]
fn invalid_place_diagnostics_have_source_locations() {
    let source = r#"
            main :: proc() i32 {
                missing = 1
                value : i32 = 1
                value^ = 2
                return value
            }
        "#;

    let (db, source_id) = Database::from_source("<test>", source);
    let diagnostics = db.located_mir_diagnostics(source_id);
    let missing = diagnostics
        .iter()
        .find(|diag| diag.message.contains("unknown binding `missing`"))
        .unwrap_or_else(|| panic!("expected missing binding diagnostic: {diagnostics:?}"));
    let deref = diagnostics
        .iter()
        .find(|diag| {
            diag.message
                .contains("cannot dereference non-pointer type `i32`")
        })
        .unwrap_or_else(|| panic!("expected invalid dereference diagnostic: {diagnostics:?}"));

    assert!(missing.range.is_some(), "{missing:?}");
    assert!(deref.range.is_some(), "{deref:?}");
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
    let diagnostics = db.mir(source_id).diagnostics;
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
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        "#;

    let (db, source_id) = Database::from_source("<test>", source);
    let input_use = source.find("input\n").unwrap();
    let value_use = source.rfind("value").unwrap();
    let input_def = source.find("input: mut i64").unwrap();
    let value_def = source.find("value ::").unwrap();

    assert_eq!(
        db.definition_at(source_id, input_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath("<test>".to_string().into()),
            source_path: Some("<test>".to_string()),
            span: Span::new(input_def, input_def + "input".len()),
        })
    );
    assert_eq!(db.definition_note_at(source_id, input_use), None);
    assert_eq!(
        db.definition_at(source_id, value_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath("<test>".to_string().into()),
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
            main :: proc (input: mut i64,) i64 {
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
            ty: "i64".to_string(),
            value: None,
            note: None,
            definition: Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string().into()),
                source_path: Some("<test>".to_string()),
                span: Span::new(
                    source.find("input: mut i64").unwrap(),
                    source.find("input: mut i64").unwrap() + "input".len()
                ),
            }),
        })
    );
    assert_eq!(
        db.hover_at(source_id, value_use),
        Some(HoverInfo {
            ty: "i64".to_string(),
            value: None,
            note: Some("value note".to_string()),
            definition: Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string().into()),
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
                x : i64,
                y : i64,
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
            module_key: ModuleKey::SourcePath("<test>".to_string().into()),
            source_path: Some("<test>".to_string()),
            span: Span::new(struct_def, struct_def + "Vec2".len()),
        })
    );
    assert_eq!(
        db.definition_at(source_id, return_ty_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath("<test>".to_string().into()),
            source_path: Some("<test>".to_string()),
            span: Span::new(struct_def, struct_def + "Vec2".len()),
        })
    );
    assert_eq!(
        db.definition_at(source_id, binding_ty_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath("<test>".to_string().into()),
            source_path: Some("<test>".to_string()),
            span: Span::new(struct_def, struct_def + "Vec2".len()),
        })
    );
    assert_eq!(
        db.hover_at(source_id, binding_ty_use),
        Some(HoverInfo {
            ty: "type".to_string(),
            value: None,
            note: Some("vector note".to_string()),
            definition: Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string().into()),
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
                x : i64,

                ; zero note
                zero :: proc() i64 {
                    return 0
                }
            }

            main :: proc() i64 {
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
            module_key: ModuleKey::SourcePath("<test>".to_string().into()),
            source_path: Some("<test>".to_string()),
            span: Span::new(member_def, member_def + "zero".len()),
        })
    );
    assert_eq!(
        db.hover_at(source_id, member_use),
        Some(HoverInfo {
            ty: "proc() i64".to_string(),
            value: Some("Vec2.zero".to_string()),
            note: Some("zero note".to_string()),
            definition: Some(DefinitionLocation {
                module_key: ModuleKey::SourcePath("<test>".to_string().into()),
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
    let typed = db.full_typed_module(source_id).value;
    let Decl::Proc(proc) = &typed.module.decls[0] else {
        panic!("expected proc");
    };
    let ysa_sema::Stmt::Bind { binding, value, .. } = &proc.body.statements[0] else {
        panic!("expected import binding");
    };
    assert_eq!(binding.name, "std");
    assert_eq!(
        value.ty,
        Type::Module(CanonicalPath::new(ModuleKey::SourcePath(
            standard_library_source_path().into()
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
            add :: proc() i64 {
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
            module_key: ModuleKey::SourcePath("src/math.ysa".to_string().into()),
            source_path: Some("src/math.ysa".to_string()),
            span: Span::new(
                math.find("add :: proc").unwrap(),
                math.find("add :: proc").unwrap() + "add".len()
            ),
        })
    );

    let typed = db.full_typed_module(main_id).value;
    let Decl::Proc(proc) = &typed.module.decls[0] else {
        panic!("expected proc");
    };
    let ysa_sema::Stmt::Bind { value, .. } = &proc.body.statements[1] else {
        panic!("expected imported member binding");
    };
    assert_eq!(
        value.ty,
        Type::Proc {
            params: Arc::from([]),
            return_type: Arc::new(Type::I64),
        }
    );
}

#[test]
fn resolves_source_imported_module_const_alias_members() {
    let main = r#"
            main :: proc() i32 {
                math :: @import("./math.ysa")
                return math.Name.Value
            }
        "#;
    let math = r#"
            Name :: @This()
            Value :: 42
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let typed = db.full_typed_module(main_id).value;
    let Decl::Proc(proc) = &typed.module.decls[0] else {
        panic!("expected proc");
    };
    let ysa_sema::Stmt::Return {
        value: Some(expr), ..
    } = &proc.body.statements[1]
    else {
        panic!("expected return");
    };
    assert_eq!(expr.const_value, Some(Value::Int(42)));
}

#[test]
fn resolves_nested_imported_container_members() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.Outer.Inner.Value
            }
        "#;
    let math = r#"
            Outer :: struct {
                Inner :: struct {
                    Value :: 42
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let typed = db.full_typed_module(main_id).value;
    let Decl::Proc(proc) = &typed.module.decls[1] else {
        panic!("expected proc");
    };
    let ysa_sema::Stmt::Return {
        value: Some(expr), ..
    } = &proc.body.statements[0]
    else {
        panic!("expected return");
    };
    assert_eq!(expr.const_value, Some(Value::Int(42)));
}

#[test]
fn resolves_imported_container_methods() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.Counter.answer()
            }
        "#;
    let math = r#"
            Counter :: struct {
                answer :: proc() i32 {
                    return 42
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_proc_calls_and_value_methods() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.make_pair().sum()
            }
        "#;
    let math = r#"
            Pair :: struct {
                left : i32,
                right : i32,

                sum :: proc(self: Pair) i32 {
                    return self.left + self.right
                }
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_aggregates_passed_to_imported_procs() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                pair := math.make_pair()
                return math.sum_pair(pair)
            }
        "#;
    let math = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            sum_pair :: proc(pair: Pair) i32 {
                return pair.left + pair.right
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_tag_values_and_matches() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                value := math.make_answer()
                match value {
                    .int |value| => {
                        return value
                    }
                    .empty => {
                        return 0
                    }
                }
            }
        "#;
    let math = r#"
            Answer :: tag {
                empty : void,
                int : i32,
            }

            make_answer :: proc() Answer {
                return Answer.int{42}
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_error_unions() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                value := math.parse() catch |err| {
                    match err {
                        .invalid => {
                            give 0
                        }
                    }
                }
                return value
            }
        "#;
    let math = r#"
            ParseError :: error {
                invalid,
            }

            parse :: proc() ParseError!i32 {
                return 42
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_struct_type_aliases_in_params_and_returns() {
    let main = r#"
            math :: @import("./math.ysa")
            Pair :: math.Pair

            sum_pair :: proc(pair: Pair) i32 {
                return pair.left + pair.right
            }

            make_local :: proc() Pair {
                return math.make_pair()
            }

            main :: proc() i32 {
                pair : Pair = make_local()
                return sum_pair(pair)
            }
        "#;
    let math = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_comptime_type_calls_in_typed_positions() {
    let main = r#"
            math :: @import("./math.ysa")

            sum_pair :: proc(pair: math.Pair(i32)) i32 {
                return pair.left + pair.right
            }

            main :: proc() i32 {
                pair : math.Pair(i32) = math.make_pair()
                return sum_pair(pair)
            }
        "#;
    let math = r#"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            make_pair :: proc() Pair(i32) {
                return Pair(i32).{
                    left: 20,
                    right: 22,
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_nested_comptime_type_calls_in_typed_positions() {
    let main = r#"
            math :: @import("./math.ysa")

            sum_pair :: proc(pair: math.Types.Pair(i32)) i32 {
                return pair.left + pair.right
            }

            main :: proc() i32 {
                pair : math.Types.Pair(i32) = math.make_pair()
                return sum_pair(pair)
            }
        "#;
    let math = r#"
            Types :: struct {
                Pair :: comptime proc(T: type) type {
                    return struct {
                        left : T,
                        right : T,
                    }
                }
            }

            make_pair :: proc() Types.Pair(i32) {
                return Types.Pair(i32).{
                    left: 20,
                    right: 22,
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_tag_type_aliases_in_params() {
    let main = r#"
            math :: @import("./math.ysa")
            Answer :: math.Answer

            unwrap :: proc(value: Answer) i32 {
                match value {
                    .int |item| => {
                        return item
                    }
                    .empty => {
                        return 0
                    }
                }
            }

            main :: proc() i32 {
                return unwrap(math.make_answer())
            }
        "#;
    let math = r#"
            Answer :: tag {
                empty : void,
                int : i32,
            }

            make_answer :: proc() Answer {
                return Answer.int{42}
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn resolves_imported_error_type_aliases_in_returns() {
    let main = r#"
            math :: @import("./math.ysa")
            ParseError :: math.ParseError

            run :: proc() ParseError!i32 {
                return math.parse()
            }

            fail :: proc() ParseError!i32 {
                return ParseError.invalid
            }

            main :: proc() i32 {
                value := fail() catch |err| {
                    match err {
                        .invalid => {
                            give 0
                        }
                    }
                }
                return value
            }
        "#;
    let math = r#"
            ParseError :: error {
                invalid,
            }

            parse :: proc() ParseError!i32 {
                return 42
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let typed = db.full_typed_module(main_id).value;
    let run = typed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "run" => Some(proc),
            _ => None,
        })
        .unwrap();
    let Type::ErrorUnion { error, payload } = &run.return_type else {
        panic!("expected error union return");
    };
    assert!(matches!(payload.as_ref(), Type::I32));
    assert!(
        matches!(error.as_ref(), Type::Aggregate(aggregate)
            if aggregate.name.as_ref() == "ParseError"
                && aggregate.module_key == Some(ModuleKey::SourcePath("src/math.ysa".to_string().into()))
        ),
        "{error:?}"
    );
}

#[test]
fn validates_direct_protocol_conformance_with_self_signatures() {
    let source = r#"
            Equatable :: protocol {
                same :: proc(self: Self, other: Self) bool
            }

            Point :: struct {
                x : i32,

                same :: proc(self: Point, other: Point) bool {
                    return self.x == other.x
                }
            }

            check :: proc(T: @conforms(Equatable), left: T, right: T) bool {
                return left.same(right)
            }

            main :: proc() i32 {
                left :: Point.{ x: 1 }
                right :: Point.{ x: 1 }
                match check(Point, left, right) {
                    true => {
                        return 1
                    }
                    false => {
                        return 0
                    }
                }
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn validates_imported_container_member_protocol_conformance() {
    let main = r#"
            math :: @import("./math.ysa")

            Equatable :: protocol {
                same :: proc(self: Self, other: Self) bool
            }

            check :: proc(T: @conforms(Equatable), left: T, right: T) bool {
                return left.same(right)
            }

            main :: proc() i32 {
                left :: math.Point.{ x: 1 }
                right :: math.Point.{ x: 2 }
                match check(math.Point, left, right) {
                    true => {
                        return 1
                    }
                    false => {
                        return 0
                    }
                }
            }
        "#;
    let math = r#"
            Point :: struct {
                x : i32,

                same :: proc(self: Point, other: Point) bool {
                    return self.x == other.x
                }
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn reachable_graph_keeps_multiple_specializations_of_same_proc() {
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                left :: identity(i32, 20)
                right :: identity(u64, 22)
                return left + @intCast(i32, right)
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let reachable = reachable_typed_modules_query(&db, db.lookup_source(source_id));
    let module = reachable
        .iter()
        .find(|module| module.source == db.lookup_source(source_id))
        .unwrap();
    let mut instantiated = module
        .typed
        .module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Proc(proc)
                if proc.name == "identity" && proc.canonical_path.instantiation.is_some() =>
            {
                Some(proc.return_type.display())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    instantiated.sort();

    assert_eq!(instantiated, vec!["i32", "u64"]);
}

#[test]
fn reachable_graph_specializes_imported_generic_in_owner_module() {
    let main = r#"
            gen :: @import("./gen.ysa")

            main :: proc() i32 {
                return gen.identity(i32, 20)
            }
        "#;
    let generic_module = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }
        "#;

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    let gen_id = db.insert_source("src/gen.ysa", generic_module);
    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let reachable = reachable_typed_modules_query(&db, db.lookup_source(main_id));
    let gen_module = reachable
        .iter()
        .find(|module| module.source == db.lookup_source(gen_id))
        .unwrap();
    assert!(
        gen_module.typed.module.decls.iter().any(|decl| matches!(
            decl,
            Decl::Proc(proc)
                if proc.name == "identity"
                    && proc.canonical_path.instantiation.as_deref() == Some("i32")
                    && proc.return_type == Type::I32
        )),
        "{:?}",
        gen_module.typed.module.decls
    );
}

#[test]
fn program_graph_records_reified_specializations() {
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                left :: identity(i32, 20)
                right :: identity(u64, 22)
                return left + @intCast(i32, right)
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let graph = program_graph_query(&db, db.lookup_source(source_id));
    let mut instantiations = graph
        .reified_specializations
        .iter()
        .map(|specialization| {
            (
                specialization.source.mangle(),
                specialization
                    .instantiated
                    .instantiation
                    .as_ref()
                    .unwrap()
                    .to_string(),
            )
        })
        .collect::<Vec<_>>();
    instantiations.sort();

    assert_eq!(
        instantiations,
        vec![
            ("src/main.ysa::identity".to_string(), "i32".to_string()),
            ("src/main.ysa::identity".to_string(), "u64".to_string())
        ]
    );
}

#[test]
fn full_typed_module_uses_program_graph_specializations() {
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                return identity(i32, 20)
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let typed = db.full_typed_module(source_id).value;

    assert!(
        typed.module.decls.iter().any(|decl| matches!(
            decl,
            Decl::Proc(proc)
                if proc.name == "identity"
                    && proc.canonical_path.instantiation.as_deref() == Some("i32")
                    && proc.return_type == Type::I32
        )),
        "{:?}",
        typed.module.decls
    );
    let main = typed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "main" => Some(proc),
            _ => None,
        })
        .expect("main proc");
    let ysa_sema::Stmt::Return {
        value: Some(call), ..
    } = &main.body.statements[0]
    else {
        panic!("expected return call");
    };
    assert_eq!(
        call.resolved_to
            .as_ref()
            .and_then(|resolved| resolved.canonical_path.as_ref())
            .and_then(|path| path.instantiation.as_deref()),
        Some("i32")
    );
}

#[test]
fn specialized_proc_body_diagnostics_point_to_generic_source() {
    let source = r#"
            bad :: proc(T: type, value: T) T {
                return true
            }

            main :: proc() i32 {
                return bad(i32, 1)
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let diagnostics = db.located_mir_diagnostics(source_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
        .unwrap_or_else(|| panic!("expected specialized return diagnostic: {diagnostics:?}"));
    let true_expr = source.find("true").unwrap();

    assert_eq!(
        diagnostic.span,
        Some(Span::new(true_expr, true_expr + "true".len()))
    );
    assert_eq!(diagnostic.range.as_ref().unwrap().start.line, 3);
}

#[test]
fn full_diagnostics_include_specialized_proc_body_errors() {
    let source = r#"
            bad :: proc(T: type, value: T) T {
                return true
            }

            main :: proc() i32 {
                return bad(i32, 1)
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let diagnostics = db.located_full_diagnostics(source_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
        .unwrap_or_else(|| panic!("expected specialized return diagnostic: {diagnostics:?}"));
    let true_expr = source.find("true").unwrap();

    assert_eq!(
        diagnostic.span,
        Some(Span::new(true_expr, true_expr + "true".len()))
    );
}

#[test]
fn hover_reports_slice_and_pointer_types() {
    let source = r#"
            main :: proc(
                bytes: []u8,
            ) u64 {
                length : u64 : bytes.len
                head : [*]u8 : bytes.ptr
                return length
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let len_use = source.find("bytes.len").unwrap() + "bytes.".len();
    let ptr_use = source.find("bytes.ptr").unwrap() + "bytes.".len();

    assert_eq!(db.hover_at(source_id, len_use).unwrap().ty, "u64");
    assert_eq!(db.hover_at(source_id, ptr_use).unwrap().ty, "[*]u8");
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
                value : i32 = 7
                return value
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source);
    let mir = db.mir(source_id).value;

    assert_eq!(mir.functions.len(), 1);
    assert!(!mir.functions[0].blocks.is_empty());
}
