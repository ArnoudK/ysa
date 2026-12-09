mod checks;
mod comptime;
mod incremental;
mod integers;
mod nesting;
mod source_limits;
mod test_blocks;
use std::{collections::HashSet, sync::Arc};

trait RequiredOption<T> {
    fn required(self) -> T;
    fn required_with(self, context: &str) -> T;
}

impl<T> RequiredOption<T> for Option<T> {
    fn required(self) -> T {
        self.required_with("expected test value")
    }

    fn required_with(self, context: &str) -> T {
        let Some(value) = self else {
            panic!("{context}");
        };
        value
    }
}

impl<T, E: std::fmt::Debug> RequiredOption<T> for Result<T, E> {
    fn required(self) -> T {
        self.required_with("expected successful test result")
    }

    fn required_with(self, context: &str) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }
}

use ysa_diagnostics::{DiagnosticKind, Severity, Span};
use ysa_sema::{CanonicalPath, Decl, ModuleKey, Type, Value, standard_library_source_path};

use super::{
    Database, DefinitionLocation, HoverInfo, LspWorkspace, SemanticTokenKind, SignatureHelp,
    program_graph_query,
};

mod effects;
mod program_graph;

#[test]
fn comptime_assertion_reports_imported_sources_and_refreshes_capture_text() {
    let mut db = Database::new();
    let main = "helper :: @import(\"./helper.ysa\")\nmain :: proc(item: helper.Checked(0)) i32 { return item.value }";
    let root = db.insert_source("src/main.ysa", main);
    let source = "validate :: comptime proc(size: i32) bool {\n    @assert(size > 0, \"size must be positive\")\n    return true\n}\npub Checked :: comptime proc(size: i32) type {\n    _ = validate(size)\n    return struct { value: i32 }\n}";
    let helper = db.insert_source("src/helper.ysa", source);
    for condition in ["size > 0", "size  >  0"] {
        db.update_source(helper, source.replace("size > 0", condition));
        let diagnostics = db.full_diagnostics(root);
        let diagnostic = diagnostics
            .iter()
            .find(|d| d.message.contains("assertion failed"))
            .required();
        assert_eq!(diagnostic.source_path.as_deref(), Some("src/helper.ysa"));
        let report = &diagnostic.message;
        for expected in [
            format!("  {condition}\n"),
            "size = 0 (at 2:13)".into(),
            "at src/helper.ysa:2:5".into(),
            "from src/helper.ysa:6:9".into(),
            "from src/main.ysa:2:20".into(),
        ] {
            assert!(report.contains(&expected), "missing {expected}: {report}");
        }
        assert!(diagnostic.span.is_some());
    }
}

#[test]
fn missing_disk_source_returns_path_aware_io_error() {
    let missing_path = std::env::temp_dir().join(format!(
        "ysa-missing-source-{}-{}.ysa",
        std::process::id(),
        std::thread::current().name().unwrap_or("unnamed")
    ));
    let path = missing_path.to_string_lossy();
    let mut db = Database::new();

    let Err(error) =
        crate::source_loading::load_source_graph(&mut db, &path, &mut HashSet::new(), None)
    else {
        panic!("missing source should return an I/O error");
    };

    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert!(error.to_string().contains(path.as_ref()));
}

#[test]
fn exposes_parse_sema_and_mir_queries() {
    let source = r"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
                value :: 1
                return value
            }
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    assert!(
        db.diagnostics(source_id).is_empty(),
        "{:?}",
        db.diagnostics(source_id)
    );
    assert_eq!(db.parse(source_id).value.items.len(), 2);
    assert_eq!(db.declared_module(source_id).value.source_heads.len(), 2);
    assert_eq!(db.declared_module(source_id).value.module_id.0, source_id.0);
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
    assert_eq!(db.typed_module(source_id).value.module.containers.len(), 2);
    assert_eq!(
        db.typed_module(source_id).value.module.module_id.0,
        source_id.0
    );
    assert_eq!(db.mir(source_id).value.required().functions.len(), 1);
    let facts = db.proc_expr_facts(source_id, 1);
    assert!(!facts.is_empty());
    assert_eq!(db.comptime_value(source_id, 1, 0), Some(Value::Int(1)));
    assert_eq!(db.comptime_value(source_id, 1, 1), Some(Value::Int(1)));
}

#[test]
fn lsp_workspace_updates_open_document_diagnostics() {
    let good = r"
            main :: proc () i64 {
                value :: 1
                return value
            }
        ";
    let bad = r"
            main :: proc () i64 {
                value :: true
                return value
            }
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    let source_id = workspace.open_document(path, bad);
    let diagnostics = workspace.located_mir_diagnostics(path).required();
    let diagnostic = diagnostics
        .iter()
        .find(|diag| diag.message.contains("Return type mismatch."))
        .required();
    assert_eq!(diagnostic.severity, Severity::Error);
    assert_eq!(diagnostic.range.as_ref().required().start.line, 4);
    let value = bad.rfind("value").required();
    assert_eq!(diagnostic.span, Some(Span::new(value, value + 5)));

    let changed_source_id = workspace.change_document(path, good);
    assert_eq!(changed_source_id, source_id);
    let diagnostics = workspace.mir_diagnostics(path).required();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn lsp_workspace_returns_semantic_signature_help() {
    let source = r"
        choose :: proc(left: i32, right: i64) bool {
            return true
        }

        main :: proc() bool {
            return choose(1, 2)
        }
    ";
    let path = "src/main.ysa";
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let cursor = source.rfind("2)").required();
    assert_eq!(
        workspace.signature_help_at(path, cursor),
        Some(SignatureHelp {
            label: "proc(left: i32, right: i64) bool".to_string(),
            parameters: vec!["left: i32".to_string(), "right: i64".to_string()],
            active_parameter: 1,
        })
    );
}

#[test]
fn semantic_tokens_use_resolved_declaration_kinds() {
    let source = "Count :: struct {}\nmake :: proc() Count { return Count.{} }\n";
    let path = "src/main.ysa";
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let tokens = workspace.semantic_tokens(path);
    assert!(tokens.iter().any(|token| {
        token.span.start == source.find("Count").required() && token.kind == SemanticTokenKind::Type
    }));
    assert!(tokens.iter().any(|token| {
        token.span.start == source.find("make").required()
            && token.kind == SemanticTokenKind::Function
    }));
    assert!(tokens.iter().any(|token| {
        token.span.start == source.match_indices("Count").nth(1).required().0
            && token.kind == SemanticTokenKind::Type
    }));
}

#[test]
fn inlay_hints_cover_only_inferred_bindings() {
    let source = r"
        main :: proc(input: i32) i32 {
            inferred :: input
            explicit : i32 = input
            return inferred
        }
    ";
    let path = "src/main.ysa";
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let hints = workspace.inlay_hints(path);
    assert_eq!(hints.len(), 1);
    assert_eq!(hints[0].position, source.find("inferred").required() + 8);
    assert_eq!(hints[0].label, ": i32");
}

#[test]
fn code_actions_are_derived_from_error_union_guidance() {
    let source = r"
        Failure :: error { bad, }
        parse :: proc() Failure!i32 { return Failure.bad }
        main :: proc() Failure!i32 {
            value : i32 = parse()
            return value
        }
    ";
    let path = "src/main.ysa";
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let actions = workspace.code_actions(path, Span::new(0, source.len()));
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].title, "Propagate the error union with `try`");
    assert_eq!(actions[0].new_text, "try ");
    assert_eq!(actions[0].span.start, source.rfind("parse()").required());
}

/// Only a plain integer literal gets the `.0` fix; a named integer constant
/// would become a field access.
#[test]
fn code_actions_write_float_literals_for_integer_literals_only() {
    let source = r"
        COUNT :: 3
        main :: proc() i32 {
            width : f32 = 1_024
            height : f64 = COUNT
            return 0
        }
    ";
    let path = "src/main.ysa";
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let actions = workspace.code_actions(path, Span::new(0, source.len()));
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0].title, "Write the float literal `1_024.0`");
    assert_eq!(actions[0].new_text, ".0");
    assert_eq!(actions[0].span.start, source.find("1_024").required() + 5);
}

#[test]
fn lsp_workspace_hovers_specialized_generic_call_result() {
    let source = r"
            first :: proc(T: type, items: []T) T {
                return items[0]
            }

            main :: proc(values: []i32) i32 {
                picked :: first(i32, values)
                return picked
            }
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let call_use = source.find("first(i32, values)").required();

    assert_eq!(workspace.hover_at(path, call_use).required().ty, "i32");
    assert_eq!(
        workspace.definition_at(path, call_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath(path.to_string().into()),
            source_path: Some(path.to_string()),
            span: Span::new(
                source.find("first :: proc").required(),
                source.find("first :: proc").required() + "first".len()
            ),
        })
    );
}

#[test]
fn lsp_workspace_hover_includes_compile_time_known_value() {
    let source = r"
            main :: proc() i32 {
                value :: 42
                return value
            }
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let value_use = source.rfind("value").required();
    let hover = workspace.hover_at(path, value_use).required();

    assert_eq!(hover.ty, "i32");
    assert_eq!(hover.value, Some("42".to_string()));
}

#[test]
fn lsp_workspace_invalidates_open_documents_when_import_appears_later() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
    let math = r"
            pub answer :: proc() i32 {
                return 42
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", main);
    let diagnostics = workspace.mir_diagnostics("src/main.ysa").required();
    assert!(
        diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownModule { module } if module == "src/math.ysa"
        )),
        "{diagnostics:?}"
    );

    workspace.open_document("src/math.ysa", math);
    let diagnostics = workspace.mir_diagnostics("src/main.ysa").required();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn lsp_workspace_handles_incomplete_nested_const_without_panicking() {
    let source = r"
            Box :: struct {
                value ::
            }

            main :: proc() i32 {
                return 0
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);

    let diagnostics = workspace.located_diagnostics("src/main.ysa").required();
    assert!(!diagnostics.is_empty(), "{diagnostics:?}");
    assert!(
        diagnostics
            .iter()
            .all(|diagnostic| diagnostic.range.is_some())
    );

    let offset = source.find("value").required() + "value".len();
    let _ = workspace.hover_at("src/main.ysa", offset);
    let completions = workspace.completions_at("src/main.ysa", offset);
    assert!(completions.iter().all(|item| !item.label.is_empty()));
}

#[test]
fn lsp_workspace_handles_incomplete_comptime_type_call_without_panicking() {
    let source = r"
            Pair :: comptime proc(T: type) type {
                return struct {
                    value : T,
                }
            }

            main :: proc(value: Pair() i32 {
                return value.value
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);

    let diagnostics = workspace.located_diagnostics("src/main.ysa").required();
    assert!(!diagnostics.is_empty(), "{diagnostics:?}");
    let offset = source.find("value.value").required() + "value.".len();
    let _ = workspace.hover_at("src/main.ysa", offset);
    let _ = workspace.completions_at("src/main.ysa", offset);
}

#[test]
fn lsp_workspace_keeps_local_completion_with_unresolved_names() {
    let source = r"
            main :: proc(input: i32) i32 {
                value :: missing_name
                return in
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);

    let offset = source.rfind("in").required() + "in".len();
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
fn lsp_workspace_loads_relative_imports_from_disk() {
    let directory = std::env::temp_dir().join(format!(
        "ysa-lsp-relative-import-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("unnamed")
    ));
    std::fs::create_dir(&directory).required();
    let main_path = directory.join("main.ysa");
    std::fs::write(directory.join("math.ysa"), "pub answer :: 42\n").required();

    let source = "math :: @import(\"./math.ysa\")\nmain :: proc() i32 { return math.answer }\n";
    let path = main_path.to_string_lossy().into_owned();
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(&path, source);
    let offset = source.find("math.answer").required() + "math.".len();

    assert_eq!(
        workspace
            .completions_at(&path, offset)
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["answer"]
    );
    std::fs::remove_dir_all(directory).required();
}

#[test]
fn lsp_workspace_filters_imported_module_member_completions_by_prefix() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.answer()
            }
        "#;
    let math = r"
            pub answer :: proc() i32 {
                return 42
            }

            pub amount :: 3
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", main);
    workspace.open_document("src/math.ysa", math);
    let offset = main.rfind("math.an").required() + "math.an".len();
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
fn imported_visibility_is_enforced_in_diagnostics_and_completion() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.visible()
            }
        "#;
    let math = r"
            hidden :: proc() i32 { return 1 }
            pub visible :: proc() i32 { return 2 }
        ";
    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", main);
    workspace.open_document("src/math.ysa", math);

    let offset = main.find("math.visible").required() + "math.".len();
    let completions = workspace.completions_at("src/main.ysa", offset);
    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["visible"]
    );

    let private_use = main.replace("visible", "hidden");
    let mut private_workspace = LspWorkspace::new().required();
    private_workspace.open_document("src/main.ysa", &private_use);
    private_workspace.open_document("src/math.ysa", math);
    let diagnostics = private_workspace.mir_diagnostics("src/main.ysa").required();
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.message.contains("`hidden` is private")
                && diagnostic.message.contains("add `pub`")
                && diagnostic.source_path.as_deref() == Some("src/main.ysa")
        }),
        "{diagnostics:?}"
    );
}

#[test]
fn lsp_workspace_completes_struct_fields() {
    let source = r"
            pub Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc(pair: Pair) i32 {
                return pair.left
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind("pair.").required() + "pair.".len();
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
    let source = r"
            pub Answer :: tag {
                no : void,
                yes : i32,
            }

            main :: proc() Answer {
                return Answer.yes{42}
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind("Answer.").required() + "Answer.".len();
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
fn lsp_workspace_completes_tag_variants_from_each_expected_type_context() {
    for body in [
        "main :: proc() Answer {\n    value : Answer = .ye\n    return value\n}",
        "main :: proc() Answer { return .ye }",
        "main :: proc() Answer {\n    value : Answer = Answer.no\n    value = .ye\n    return value\n}",
        "take :: proc(answer: Answer) Answer { return answer } main :: proc() Answer { return take(.ye) }",
        "Box :: struct { answer: Answer } main :: proc() Box { return Box.{answer: .ye} }",
        "main :: proc(value: Answer) i32 { match value { .ye => { return 1 } _ => { return 0 } } }",
    ] {
        let source = format!("Answer :: tag {{ no: void, yes: i32 }}\n{body}");
        let mut workspace = LspWorkspace::new().required();
        workspace.open_document("src/main.ysa", &source);
        let offset = source.rfind(".ye").required() + 3;
        let completions = workspace.completions_at("src/main.ysa", offset);
        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            [".yes"],
            "{body}"
        );
    }
}

#[test]
fn lsp_workspace_completes_local_bindings_and_params() {
    let source = r"
            main :: proc(input: i32) i32 {
                inner :: 2
                return in
            }
        ";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);
    let offset = source.rfind("in").required() + "in".len();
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
    for (prefix, label) in [
        ("@imp", "@import"),
        ("@ass", "@assert"),
        ("@floatF", "@floatFromInt"),
        ("@offs", "@offsetOf"),
    ] {
        let source = format!(
            r"
            main :: proc() i32 {{
                value :: {prefix}
                return 0
            }}
        "
        );

        let mut workspace = LspWorkspace::new().required();
        workspace.open_document("src/main.ysa", &source);
        let offset = source.find(prefix).required() + prefix.len();
        let completions = workspace.completions_at("src/main.ysa", offset);

        assert_eq!(
            completions
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec![label]
        );
    }
}

#[test]
fn lsp_workspace_completes_generated_builtin_target_fields() {
    let source = r#"
            builtin :: @import("builtin")

            main :: proc() i32 {
                value :: builtin.target.os
                return 0
            }
        "#;

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document("src/main.ysa", source);
    let offset = source.find("builtin.target.").required() + "builtin.target.".len();
    let completions = workspace.completions_at("src/main.ysa", offset);
    assert_eq!(
        completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["arch", "kind", "os", "triple"]
    );
}

#[test]
fn lsp_workspace_hovers_generated_type_members() {
    let source = r"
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
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let member_use = source.find("pair.left").required() + "pair.".len();

    assert_eq!(workspace.hover_at(path, member_use).required().ty, "i32");
}

#[test]
fn lsp_workspace_definition_for_generated_type_points_to_type_call() {
    let source = r"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left : T,
                    right : T,
                }
            }

            main :: proc(pair: Pair(i32)) i32 {
                return pair.left
            }
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let type_use = source.find("Pair(i32)").required();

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
    let source = r"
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
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    workspace.open_document(path, source);
    let type_call = source.rfind("Box(i32)").required();
    let member_use = source.rfind("get").required();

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
    let source = r"
            main :: proc () i64 {
                return 1
            }
        ";
    let path = "src/main.ysa";

    let mut workspace = LspWorkspace::new().required();
    let source_id = workspace.open_document(path, source);

    assert_eq!(workspace.close_document(path), Some(source_id));
    assert_eq!(workspace.source_id_for_path(path), Some(source_id));
    assert!(workspace.diagnostics(path).required().is_empty());
}

#[test]
fn mir_only_lowers_reachable_proc_bodies() {
    let source = r"
            main :: proc() i32 {
                return 1
            }

            unused :: proc() i32 {
                return 2
            }
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    let result = db.mir(source_id);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let mir = result.value.required();
    assert_eq!(mir.functions.len(), 1);
    assert_eq!(mir.functions[0].name, "main");
}

#[test]
fn reference_errors_in_unreached_procedures_are_reported() {
    let source = r"
            leak :: proc() []i32 {
                local : [2]i32 = [1, 2]
                return local[0..2]
            }

            main :: proc() i32 {
                return 0
            }
        ";
    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    for diagnostics in [
        db.mir_diagnostics(source_id),
        db.full_diagnostics(source_id),
    ] {
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| {
                diagnostic
                    .message
                    .starts_with("cannot return a view of storage in the current frame")
            })
            .required_with("expected the frame view error");
        let span = diagnostic.span.required();
        assert_eq!(&source[span.start..span.end], "local[0..2]");
    }
}

#[test]
fn c_abi_errors_are_reported_by_check_and_ide_diagnostics() {
    let source = r#"
            Style :: tag { body, title }
            native :: @extern(.c, "native", proc(style: Style) i32)

            main :: proc() i32 {
                return 0
            }
        "#;
    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    for diagnostics in [
        db.mir_diagnostics(source_id),
        db.full_diagnostics(source_id),
    ] {
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains("tag `Style` is not supported"))
            .required_with("expected the C ABI error");
        let span = diagnostic.span.required();
        assert!(source[span.start..span.end].starts_with("@extern("));
    }
}

#[test]
fn procedure_values_cross_the_c_abi_only_as_extern_callbacks() {
    let source = r#"
            Handler :: struct { run: proc(value: i32) i32 }

            returns_proc :: @extern(.c, "returns_proc", proc() proc(value: i32) i32)
            nested_proc :: @extern(.c, "nested_proc", proc(f: proc(g: proc() void) void) void, @callbackBorrowed("f"))
            proc_field :: @extern(.c, "proc_field", proc(handler: Handler) void)
            accepted :: @extern(.c, "accepted", proc(f: proc(value: i32) i32) i32, @callbackBorrowed("f"))

            @export(.c, "takes_proc", takes_proc)

            takes_proc :: proc(f: proc() void) void {}

            main :: proc() i32 {
                return 0
            }
        "#;
    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let rejected = db
        .mir_diagnostics(source_id)
        .into_iter()
        .filter(|diagnostic| {
            diagnostic
                .message
                .contains("crosses the C ABI only as a callback parameter of an extern")
        })
        .map(|diagnostic| {
            let span = diagnostic.span.required();
            source[span.start..span.end]
                .lines()
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        rejected.len(),
        4,
        "expected the result, nested callback, field, and export: {rejected:?}"
    );
    assert!(
        rejected.iter().all(|text| !text.contains("\"accepted\"")),
        "{rejected:?}"
    );
}

#[test]
fn directly_entered_exports_take_only_scalars_and_pointers() {
    let source = r#"
            Pair :: struct { low: u32, high: u32 }

            @export(.c, "_start", start)

            start :: proc(pair: Pair) void {}

            main :: proc() i32 {
                return 0
            }
        "#;
    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("export `_start` is entered directly, without a C-ABI entry point")),
        "{diagnostics:?}"
    );
}

#[test]
fn unreached_proc_bodies_in_the_program_are_type_checked() {
    let main = r#"
            lib :: @import("./lib.ysa")

            main :: proc() i32 {
                return 1
            }

            unused :: proc() i32 {
                return true
            }

            generic :: proc(T: type, value: T) T {
                return value
            }
        "#;
    let lib = r"
            pub unused_import :: proc() i32 {
                return missing_name
            }
        ";

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/lib.ysa", lib);
    let diagnostics = db.mir_diagnostics(main_id);
    let rendered = format!("{diagnostics:?}");
    assert!(
        diagnostics.iter().any(
            |diagnostic| diagnostic.message.contains("Return type mismatch.")
                && diagnostic.source_path.as_deref() == Some("src/main.ysa")
        ),
        "{rendered}"
    );
    assert!(
        diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("unknown binding `missing_name`")
            && diagnostic.source_path.as_deref() == Some("src/lib.ysa")),
        "{rendered}"
    );
    assert_eq!(diagnostics.len(), 2, "{rendered}");
}

#[test]
fn mir_reports_reachable_imported_body_diagnostics() {
    let main = r#"
            math :: @import("./math.ysa")

            main :: proc() i32 {
                return math.bad()
            }
        "#;
    let math = r"
            pub bad :: proc() i32 {
                return true
            }
        ";

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.mir(main_id).diagnostics;
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("Return type mismatch.")
                && diag.source_path.as_deref() == Some("src/math.ysa")),
        "{diagnostics:?}"
    );
    let located = db.located_mir_diagnostics(main_id);
    let imported = located
        .iter()
        .find(|diagnostic| {
            diagnostic.message.contains("Return type mismatch.")
                && diagnostic.source_path.as_deref() == Some("src/math.ysa")
        })
        .required_with("expected imported diagnostic location");
    assert_eq!(
        imported.range.as_ref().map(|range| range.start.line),
        Some(3)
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
    let io = r"
            Io :: struct {
                canceled : bool,

                cancel_requested :: proc(self: Io) bool {
                    return self.canceled
                }
            }
        ";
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

/// A file reached through a relative path into the standard-library directory is the
/// standard-library module itself, so its types are the same types `@import("std")` exposes.
#[cfg(target_os = "linux")]
#[test]
fn relative_imports_into_std_share_the_std_module_identity() {
    let std_root = ysa_sema::StdRoot::locate();
    let repo_root = std::path::Path::new(std_root.directory())
        .parent()
        .required()
        .to_path_buf();
    let path = repo_root.join("relative-std-probe.ysa");
    let source = r#"
            std :: @import("std")
            linux_file :: @import("./std/platform/linux/file.ysa")
            main :: proc() i32 {
                spec : linux_file.Timespec = std.platform.linux.file.Timespec.{ seconds: 0, nanoseconds: 0 }
                _ = spec
                return 0
            }
        "#;

    let (db, source_id) =
        Database::from_source(path.to_string_lossy().into_owned(), source).required();
    let result = db.mir(source_id);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.value.is_some());
}

#[test]
fn body_semantic_errors_do_not_cascade_into_mir_lowering_failures() {
    let source = r#"
            std :: @import("std")
            main :: proc() i32 {
                mapping :: std.platform.linux.memory.attach(4096, 4096)
                _ = mapping
                return 0
            }
        "#;

    let (db, source_id) = Database::from_source("<test>", source).required();
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(
        diagnostics
            .iter()
            .any(|diag| diag.message.contains("has no member `attach`")),
        "{diagnostics:?}"
    );
    assert!(
        diagnostics
            .iter()
            .all(|diag| !diag.message.contains("failed to lower MIR")),
        "{diagnostics:?}"
    );
}

#[test]
fn invalid_place_diagnostics_have_source_locations() {
    let source = r"
            main :: proc() i32 {
                missing = 1
                value : i32 = 1
                value^ = 2
                return value
            }
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    assert!(db.diagnostics(source_id).is_empty());
    let raw_diagnostics = db.mir_diagnostics(source_id);
    assert!(
        raw_diagnostics.iter().any(|diag| matches!(
            &diag.kind,
            DiagnosticKind::UnknownBinding { name } if name == "missing"
        )),
        "{raw_diagnostics:?}"
    );
    assert!(
        raw_diagnostics.iter().any(|diag| matches!(
            &diag.kind,
            DiagnosticKind::NonPointerDereference { actual } if actual == "i32"
        )),
        "{raw_diagnostics:?}"
    );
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
fn goto_definition_finds_local_binding_and_param() {
    let source = r"
            ; proc note
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    let input_use = source.find("input\n").required();
    let value_use = source.rfind("value").required();
    let input_def = source.find("input: mut i64").required();
    let value_def = source.find("value ::").required();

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
    let source = r"
            ; proc note
            main :: proc (input: mut i64,) i64 {
                ; value note
                value :: input
                return value
            }
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    let input_use = source.find("input\n").required();
    let value_use = source.rfind("value").required();
    let value_def = source.find("value ::").required();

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
                    source.find("input: mut i64").required(),
                    source.find("input: mut i64").required() + "input".len()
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
    let source = r"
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
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    let struct_def = source.find("Vec2 :: struct").required();
    let param_ty_use = source.find("Vec2,\n").required();
    let return_ty_use = source
        .rfind("Vec2 {")
        .unwrap_or_else(|| source.find(") Vec2 {").required() + 2);
    let binding_ty_use = source.find("Vec2 : input").required();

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
fn type_references_target_local_and_imported_struct_definitions() {
    let main = r#"
            geometry :: @import("./geometry.ysa")

            Local :: struct {
                value : i64,
            }

            main :: proc(local: Local, point: geometry.Point) i64 {
                return local.value + point.x
            }
        "#;
    let geometry = r"
            pub Point :: struct {
                x : i64,
            }
        ";
    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/geometry.ysa", geometry);
    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let main_key = ModuleKey::SourcePath("src/main.ysa".to_string().into());
    let geometry_key = ModuleKey::SourcePath("src/geometry.ysa".to_string().into());
    let local_def = main.find("Local :: struct").required();
    let point_def = geometry.find("Point :: struct").required();
    let local_use = main.find("Local,").required();
    let point_use = main.find("geometry.Point").required();
    let references = super::type_references_query(&db, db.lookup_source(main_id));
    let summary = references
        .iter()
        .map(|reference| {
            (
                reference.span.start,
                reference.name.as_str(),
                &reference.definition_module,
                reference.definition_span.start,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        summary,
        vec![
            (local_use, "Local", &main_key, local_def),
            (point_use, "geometry.Point", &geometry_key, point_def),
        ]
    );

    assert_eq!(
        db.definition_at(main_id, point_use + "geometry.".len()),
        Some(DefinitionLocation {
            module_key: geometry_key,
            source_path: Some("src/geometry.ysa".to_string()),
            span: Span::new(point_def, point_def + "Point".len()),
        })
    );
    assert_eq!(
        db.definition_at(main_id, local_use),
        Some(DefinitionLocation {
            module_key: main_key,
            source_path: Some("src/main.ysa".to_string()),
            span: Span::new(local_def, local_def + "Local".len()),
        })
    );
}

#[test]
fn export_references_participate_in_ide_queries_and_keep_procedures_reachable() {
    let source = r#"
        @export(.c, "ysa_answer", answer)
        answer :: proc() i32 { return 42 }
    "#;
    let (db, source_id) = Database::from_source("src/lib.ysa", source).required();
    assert!(
        db.full_diagnostics(source_id).is_empty(),
        "{:?}",
        db.full_diagnostics(source_id)
    );
    let reference = source.find("answer)").required();
    let definition = source.find("answer ::").required();
    let locations = db.references_at(source_id, reference);
    assert_eq!(
        locations
            .iter()
            .map(|location| location.span.start)
            .collect::<Vec<_>>(),
        vec![reference, definition]
    );
    assert_eq!(
        db.definition_at(source_id, reference).required().span.start,
        definition
    );
    assert!(db.semantic_tokens(source_id).iter().any(|token| {
        token.span.start == reference && token.kind == SemanticTokenKind::Function
    }));

    let mir = db.mir(source_id).value.required();
    let [function] = mir.functions.as_slice() else {
        panic!("expected the exported procedure to be reachable without `main`");
    };
    let export = function.export.as_ref().required();
    assert_eq!(export.symbol, "ysa_answer");
}

#[test]
fn procedure_parameter_names_do_not_change_callable_type_identity() {
    let source = r"
        invoke :: proc(callback: proc(arg: i32) i32) i32 { return callback(42) }
        identity :: proc(value: i32) i32 { return value }
        main :: proc() i32 { return invoke(identity) }
    ";
    let (db, source_id) = Database::from_source("<callable-identity>", source).required();
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(db.mir(source_id).value.is_some());
}

#[test]
fn goto_definition_and_hover_work_for_container_members() {
    let source = r"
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
        ";

    let (db, source_id) = Database::from_source("<test>", source).required();
    let member_def = source.find("zero :: proc").required();
    let member_use = source.rfind("zero").required();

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

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let member_use = source.find("std.debug").required() + "std.".len();
    let hover = db.hover_at(source_id, member_use).required();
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
    let math = r"
            ; add note
            pub add :: proc() i64 {
                return 1
            }
        ";

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let member_use = main.find("math.add").required() + "math.".len();
    assert_eq!(
        db.definition_at(main_id, member_use),
        Some(DefinitionLocation {
            module_key: ModuleKey::SourcePath("src/math.ysa".to_string().into()),
            source_path: Some("src/math.ysa".to_string()),
            span: Span::new(
                math.find("add :: proc").required(),
                math.find("add :: proc").required() + "add".len()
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
    let math = r"
            pub Name :: @This()
            pub Value :: 42
        ";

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
    let math = r"
            pub Outer :: struct {
                pub Inner :: struct {
                    pub Value :: 42
                }
            }
        ";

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
    let math = r"
            Counter :: struct {
                answer :: proc() i32 {
                    return 42
                }
            }
        ";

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
    let math = r"
            pub Pair :: struct {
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
        ";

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
    let math = r"
            pub Pair :: struct {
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
        ";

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
                    .int |integer| => {
                        return integer
                    }
                    .empty => {
                        return 0
                    }
                }
            }
        "#;
    let math = r"
            pub Answer :: tag {
                empty : void,
                int : i32,
            }

            make_answer :: proc() Answer {
                return Answer.int{42}
            }
        ";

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
    let math = r"
            pub ParseError :: error {
                invalid,
            }

            parse :: proc() ParseError!i32 {
                return 42
            }
        ";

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
    let math = r"
            pub Pair :: struct {
                left : i32,
                right : i32,
            }

            make_pair :: proc() Pair {
                return Pair.{
                    left: 20,
                    right: 22,
                }
            }
        ";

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
    let math = r"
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
        ";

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
    let math = r"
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
        ";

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
    let math = r"
            pub Answer :: tag {
                empty : void,
                int : i32,
            }

            make_answer :: proc() Answer {
                return Answer.int{42}
            }
        ";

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
    let math = r"
            pub ParseError :: error {
                invalid,
            }

            parse :: proc() ParseError!i32 {
                return 42
            }
        ";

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
        .required();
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
    let source = r"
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
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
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
    let math = r"
            Point :: struct {
                x : i32,

                same :: proc(self: Point, other: Point) bool {
                    return self.x == other.x
                }
            }
        ";

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/math.ysa", math);

    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn reports_inferred_lifetime_errors_with_the_source_path() {
    let source = r"
            bad :: proc() ^i32 {
                value : mut i32 = 1
                return ^value
            }

            main :: proc() i32 {
                return bad()^
            }
        ";
    let (db, source_id) = Database::from_source("src/main.ysa", source).required();

    let diagnostics = db.mir_diagnostics(source_id);
    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.kind,
                DiagnosticKind::InvalidReferenceLifetime { .. }
            ) && diagnostic.span.is_some()
                && diagnostic.source_path.as_deref() == Some("src/main.ysa")
        }),
        "{diagnostics:?}"
    );
}

#[test]
fn forgotten_sources_leave_the_live_source_catalog() {
    let mut db = Database::new();
    let first = db.insert_source("first.ysa", "");
    let second = db.insert_source("second.ysa", "");
    db.source_programs.forget(first);
    assert!(!db.all_source_ids().contains(&first));
    assert!(db.all_source_ids().contains(&second));
    assert!(db.source_id_for_path("first.ysa").is_none());
    let replacement = db.insert_source("first.ysa", "main :: proc() {}");
    assert_ne!(first, replacement);
    assert!(db.source_programs.get(first).is_none());
}

#[test]
fn independent_databases_emit_the_same_generated_procedure_order() {
    let source = "identity :: proc(T: type, value: T) T { return value }\nmain :: proc() i32 {\n    _ = identity(u64, 1)\n    return identity(i32, 2)\n}";
    let mut expected = None;
    for _ in 0..4 {
        let (db, root) = Database::from_source("stable.ysa", source).required();
        let result = db.mir(root);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let mir = result.value.required();
        if let Some(expected) = &expected {
            assert_eq!(expected, &mir);
        } else {
            expected = Some(mir);
        }
    }
}
