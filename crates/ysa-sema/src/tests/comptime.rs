use super::helpers::*;
use crate::*;

#[test]
fn target_and_link_builtins_typecheck_inside_comptime_proc_matches() {
    let source = r#"
            builtin :: @import("builtin")

            select_link :: comptime proc() Link {
                match builtin.target.kind {
                    .native => {
                        return @systemLibrary("m")
                    }
                    .javascript => {
                        return @jsModule("fs")
                    }
                }
            }

            main :: proc() i32 {
                return 0
            }
        "#;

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
    let Decl::Proc(proc) = &analyzed.module.decls[1] else {
        panic!("expected comptime proc");
    };
    assert!(proc.comptime);
    assert_eq!(proc.return_type, Type::Link);

    let Stmt::Match { value, arms, .. } = &proc.body.statements[0] else {
        panic!("expected match statement");
    };
    assert_eq!(value.ty.display(), "Kind");
    assert_eq!(arms.len(), 2);

    let Stmt::Return {
        value: Some(native_expr),
        ..
    } = &arms[0].block.statements[0]
    else {
        panic!("expected native return");
    };
    assert_eq!(native_expr.ty, Type::Link);

    let Stmt::Return {
        value: Some(js_expr),
        ..
    } = &arms[1].block.statements[0]
    else {
        panic!("expected javascript return");
    };
    assert_eq!(js_expr.ty, Type::Link);
}
#[test]
fn comptime_matches_options_recursive_payloads_fields_and_guards() {
    let source = r"
        Payload :: struct { code: i32 }
        Message :: tag { payload: Payload, empty: void }

        Choose :: comptime proc(value: ?Message) type {
            match value {
                Some(.payload |{ code: code }|) if code == 7 => {
                    return struct { selected: i32 }
                }
                Some(_) => {
                    return struct { selected: u32 }
                }
                None => {
                    return struct { selected: bool }
                }
            }
        }

        Holder :: struct {
            value: Choose(Some(Message.payload{Payload.{ code: 7 }}))
        }
    ";

    let parsed = parse(source);
    let choose_syntax = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            syntax::ItemSyntax::Proc(proc) if proc.name == "Choose" => Some(proc),
            _ => None,
        })
        .required_with("expected Choose syntax");
    assert!(matches!(
        choose_syntax.body.statements.first(),
        Some(syntax::StmtSyntax::Match(_))
    ));
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let selected = analyzed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Struct(item)
                if item.generated_identity.is_some()
                    && item.fields.iter().any(|field| field.name == "selected") =>
            {
                item.fields.iter().find(|field| field.name == "selected")
            }
            _ => None,
        })
        .required_with("expected generated selected field");
    assert_eq!(selected.ty, Type::I32);
}

#[test]
fn comptime_matches_error_union_payloads_and_guards() {
    let source = r"
        Failure :: error { bad }

        Choose :: comptime proc(value: Failure!i32) type {
            match value {
                .err |failure| => {
                    match failure {
                        .bad => {
                            return struct { selected: bool }
                        }
                    }
                }
                .ok |number| if number == 7 => {
                    return struct { selected: i32 }
                }
                .ok |_| => {
                    return struct { selected: u32 }
                }
            }
        }

        Holder :: struct {
            failure: Choose(Failure.bad),
            success: Choose(7),
        }
    ";

    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let choose = analyzed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "Choose" => Some(proc),
            _ => None,
        })
        .required_with("expected Choose proc");
    assert_eq!(choose.params[0].binding.ty.display(), "Failure!i32");
    let selected_types = analyzed
        .module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Struct(item) if item.generated_identity.is_some() => item
                .fields
                .iter()
                .find(|field| field.name == "selected")
                .map(|field| (item.canonical_path.clone(), field.ty.clone())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(
        selected_types.iter().any(|(_, ty)| *ty == Type::Bool),
        "{selected_types:?}"
    );
    assert!(
        selected_types.iter().any(|(_, ty)| *ty == Type::I32),
        "{selected_types:?}"
    );
}

#[test]
fn comptime_proc_syntax_is_resolved_by_source_identity_not_head_order() {
    let source = r"
        First :: comptime proc(value: i32) type {
            return struct { selected: i32 }
        }
        Second :: comptime proc(value: i32) type {
            return struct { selected: bool }
        }
        Holder :: struct { value: Second(7) }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let mut declared = build_declared_module(
        &parsed.module,
        ModuleId(0),
        ModuleKey::SourcePath("identity.ysa".to_string().into()),
    );
    declared.source_heads.reverse();
    let collected = collect_registration_requests(&parsed.module, &declared, &test_module_roots());
    assert!(
        collected.diagnostics.is_empty(),
        "{:?}",
        collected.diagnostics
    );
    assert!(collected.requests.iter().any(|request| {
        matches!(
            request,
            RegistrationRequest::Struct { head, .. }
                if head.fields.iter().any(|field| {
                    field.name == "selected" && field.ty == Type::Bool
                })
        )
    }));
}
#[test]
fn invalid_typecheck_module_diagnostics_are_structured() {
    let protocol_source = r"
        Writer :: protocol {
            write :: proc(bytes: []u8) u64
        }

        missing_constraint :: proc(T: @conforms(Missing)) void {
        }
        ";
    let protocol_analyzed = analyze(&parse(protocol_source).module);
    assert!(
        protocol_analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::UnknownProtocol { protocol }
                    if protocol == "Missing" && diagnostic.span.is_some()
            )),
        "{:?}",
        protocol_analyzed.diagnostics
    );
}
#[test]
fn rejects_comptime_top_level_main_proc() {
    let source = r"
            main :: comptime proc() type {
                return struct {
                    value : i32,
                }
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TopLevelMainCannotBeComptime if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TopLevelMainReturnNotRuntime { actual }
                if actual == "type" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn comptime_type_calls_feed_elaboration_without_hidden_runtime_filtering() {
    let source = r#"
            Make :: comptime proc(T: type) type {
                return struct {
                    value: T,
                }
            }

            Forward :: comptime proc(T: type) type {
                chosen :: T
                return Make(chosen)
            }

            unused :: comptime proc(value: i32) Make(i32) {
                @compileError("collection must not execute value procedures")
                return Make(i32).{ value: value }
            }

            main :: proc() i64 {
                item : Make(i32) : Make(i32).{
                    value: 1,
                }
                return 1
            }
        "#;

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(
        &parsed.module,
        standalone_source_module_id(),
        module_key.clone(),
    );
    let collected = collect_registration_requests(&parsed.module, &declared, &test_module_roots());
    assert!(
        collected.diagnostics.is_empty(),
        "{:?}",
        collected.diagnostics
    );
    assert_eq!(collected.requests.len(), 1);

    let analyzed = analyze_with_module_key(&parsed.module, module_key);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    assert_eq!(analyzed.module.decls.len(), 5);

    let Decl::Proc(main) = &analyzed.module.decls[3] else {
        panic!("expected main proc");
    };
    assert_eq!(main.body.statements.len(), 2);
    assert!(
        analyzed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::Make(i32)"#))
    );
}
#[test]
fn comptime_proc_type_calls_accept_mixed_type_and_value_arguments() {
    let source = r"
            Array :: comptime proc(T: type, N: i32) type {
                return struct {
                    items: []T,
                    len: u64,
                }
            }

            main :: proc(arr: Array(i32, 4)) u64 {
                return arr.len
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/generated.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::Array(i32, 4)"#))
    );
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    assert!(
        matches!(main.params[0].binding.ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == r#"source:"src/generated.ysa"::Array(i32, 4)"#)
    );
}

#[test]
fn comptime_assertion_reports_captured_condition_and_location() {
    for (body, captures) in [
        (
            "note :: \"日本\"\n    match note { _ => { @assert(echo(size) > echo( size ), \"expected failure\") } }",
            vec![
                "size = 0 (at 13:38)",
                "echo(size) = 0 (at 13:33)",
                "size = 0 (at 13:52)",
                "echo( size ) = 0 (at 13:46)",
            ],
        ),
        (
            "present : ?bool = Some(false)\n    @assert(present orelse stopped(size), \"expected failure\")",
            vec![
                "present = Some(false) (at 13:13)",
                "size = <not evaluated> (at 13:36)",
                "stopped(size) = <not evaluated> (at 13:28)",
            ],
        ),
        (
            "present : ?bool = None\n    @assert(present orelse boxed( size ).value > 0, \"expected failure\")",
            vec![
                "present = None (at 13:13)",
                "size = 0 (at 13:35)",
                "boxed( size ) = { value: 0 } (at 13:28)",
                "boxed( size ).value = 0 (at 13:28)",
            ],
        ),
        (
            "_ = size\n    @assert(@tagRepr(Wide) == u32 and size == 0, \"expected failure\")",
            vec![
                "@tagRepr(Wide) = u16 (at 13:13)",
                "size = <not evaluated> (at 13:39)",
            ],
        ),
        (
            "_ = size\n    @assert(@sizeOf(Boxed) == 8 and @alignOf(Boxed) == 4, \"expected failure\")",
            vec![
                "@sizeOf(Boxed) = 4 (at 13:13)",
                "@alignOf(Boxed) = <not evaluated> (at 13:37)",
            ],
        ),
    ] {
        let source = format!(
            "Boxed :: struct {{ value: i32 }}\nboxed :: comptime proc(value: i32) Boxed {{ return Boxed.{{ value: value }} }}\necho :: comptime proc(value: i32) i32 {{\n    @assert(value == value)\n    return value\n}}\nstopped :: comptime proc(value: i32) bool {{\n    @compileError(\"must not execute\")\n    return true\n}}\nChecked :: comptime proc(size: i32) type {{\n    {body}\n    return struct {{ value: i32 }}\n}}\nmain :: proc(item: Checked(0)) i32 {{ return item.value }}\nWide :: tag(u16) {{\n    first,\n    second,\n}}"
        );
        let result = assertion_requests(&source);
        let diagnostic = result
            .diagnostics
            .iter()
            .find(|d| d.message.contains("expected failure"))
            .required();
        assert_eq!(
            diagnostic.source_path.as_deref(),
            Some("assert-comptime.ysa")
        );
        assert!(source[diagnostic.span.required().start..].starts_with("@assert("));
        let report = &diagnostic.message;
        let actual = report
            .lines()
            .filter(|line| line.contains(" = "))
            .map(str::trim)
            .collect::<Vec<_>>();
        assert_eq!(actual, captures, "{report}");
        assert!(!report.contains("must not execute"), "{report}");
        assert!(
            report.contains("from assert-comptime.ysa:16:20"),
            "{report}"
        );
        assert!(!report.contains("(byte "), "{report}");
    }
}

#[test]
fn comptime_assertion_rejects_generation_even_when_the_type_is_cached() {
    let source = "Generated :: comptime proc() type { return struct { value: i32 } }\nProbe :: comptime proc() bool {\n    generated :: Generated()\n    return true\n}\nCheck :: comptime proc() type {\n    @assert(Probe())\n    return struct { value: i32 }\n}\nHolder :: struct { item: Check() }";
    let result = assertion_requests(source);
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic
                .message
                .contains("condition generates a declaration")
        })
        .required();
    assert_eq!(
        diagnostic.source_path.as_deref(),
        Some("assert-comptime.ysa")
    );
    let span = diagnostic.span.required();
    assert_eq!(&source[span.start..span.end], "Probe()");
    assert_eq!(result.requests.len(), 1, "{:?}", result.requests);
    assert!(
        matches!(&result.requests[0], RegistrationRequest::Struct { head, .. } if head.name.as_str() == r#"source:"assert-comptime.ysa"::Generated()"#)
    );

    let allowed = "Generated :: comptime proc() type { return struct { value: i32 } }\nCheck :: comptime proc() type {\n    generated :: Generated()\n    @assert(true)\n    return generated\n}\nHolder :: struct { item: Check() }";
    let result = assertion_requests(allowed);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(!result.requests.is_empty());
}

#[test]
fn comptime_value_calls_are_not_collected_as_type_generators() {
    let source = "predicate :: comptime proc() bool { return true }\nmain :: proc() i32 {\n    @assert(predicate())\n    return 0\n}";
    let result = assertion_requests(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.requests.is_empty());
    // The runtime call itself is a located error: no compiler stage would ever
    // produce its `bool` result at runtime.
    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("assert-comptime.ysa".into()),
    );
    let [diagnostic] = analyzed.diagnostics.as_slice() else {
        panic!("expected one diagnostic: {:?}", analyzed.diagnostics);
    };
    assert!(
        matches!(
            &diagnostic.kind,
            DiagnosticKind::ComptimeProcCalledAtRuntime { name, return_type }
                if name == "predicate" && return_type == "bool"
        ),
        "{diagnostic:?}"
    );
    let span = diagnostic.span.required();
    assert_eq!(&source[span.start..span.end], "predicate");
}

#[test]
fn compile_time_code_may_call_value_returning_comptime_procs() {
    let source = "double :: comptime proc(value: i32) i32 { return value * 2 }\nMake :: comptime proc() type {\n    width :: double(2)\n    @assert(width == 4)\n    return struct { value: i32 }\n}\nHolder :: struct { item: Make() }";
    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("comptime-caller.ysa".into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn a_failed_instantiation_is_reported_once_for_all_its_uses() {
    let result = assertion_requests(
        "Check :: comptime proc(T: type) type {\n    @assert(T == u32, \"needs u32\")\n    return struct { value: T }\n}\nfirst :: proc(item: Check(u8)) i32 { return 0 }\nsecond :: proc(item: Check(u8)) i32 { return 0 }",
    );
    let messages: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        messages,
        ["@compileError: assertion failed in assert-comptime.ysa::Check"]
    );
}

fn assertion_requests(source: &str) -> RequestCollectionResult {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let declared = build_declared_module(
        &parsed.module,
        standalone_source_module_id(),
        ModuleKey::SourcePath("assert-comptime.ysa".into()),
    );
    collect_registration_requests(&parsed.module, &declared, &test_module_roots())
}

#[test]
fn reused_comptime_body_keeps_per_call_effects_arguments_and_diagnostics() {
    let source = "Make :: comptime proc(size: i32) type {\n    @assert(size > 0, \"positive size\")\n    return struct { value: i32 }\n}\nHolder :: struct { first: Make(1), second: Make(-1) }";
    let result = assertion_requests(source);
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("positive size"))
        .required();
    assert_eq!(
        diagnostic.source_path.as_deref(),
        Some("assert-comptime.ysa")
    );
    assert!(diagnostic.message.contains("size = -1"), "{diagnostic:?}");
    assert!(
        diagnostic.message.contains("from assert-comptime.ysa:5:44"),
        "{diagnostic:?}"
    );
    let span = diagnostic.span.required();
    assert!(source[span.start..span.end].starts_with("@assert("));
    assert_eq!(result.requests.len(), 1, "{:?}", result.requests);
}

#[test]
fn direct_comptime_entry_uses_supplied_revision_and_generated_syntax() {
    let original = parse("Check :: comptime proc() i32 { return 1 }");
    let revised = parse("Check :: comptime proc() i32 { return 2 }");
    let declared = build_declared_module(
        &original.module,
        standalone_source_module_id(),
        ModuleKey::SourcePath("revised-comptime.ysa".into()),
    );
    let head = declared
        .source_heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) => Some(proc.as_ref()),
            _ => None,
        })
        .required();
    for (module, expected) in [(&original.module, 1), (&revised.module, 2)] {
        let syntax::ItemSyntax::Proc(proc_syntax) = &module.items[0] else {
            panic!("expected direct entry syntax");
        };
        let result = evaluate_comptime_proc_with_modules(
            ComptimeModuleInput {
                module: &original.module,
                declared: &declared,
            },
            &[],
            &test_module_roots(),
            proc_syntax,
            head,
            vec![],
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(
            result.value.as_ref().and_then(ComptimeValue::as_integer),
            Some(expected)
        );
    }
}

#[test]
fn comptime_assertion_capture_budget_includes_skipped_expressions() {
    for count in [64, 65] {
        let values = vec!["value"; count - 1].join(", ");
        let skipped = format!("stopped([{values}])");
        let source = format!(
            "stopped :: comptime proc(values: []bool) bool {{\n    @compileError(\"must not execute\")\n    return false\n}}\nChecked :: comptime proc(value: bool) type {{\n    @assert(Some(true) orelse {skipped})\n    return struct {{}}\n}}\nHolder :: struct {{ item: Checked(true) }}"
        );
        let result = assertion_requests(&source);
        if count == 64 {
            assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        } else {
            let diagnostic = result
                .diagnostics
                .iter()
                .find(|d| d.message.contains("exceeds 64 captured expressions"))
                .required();
            let span = diagnostic.span.required();
            assert_eq!(&source[span.start..span.end], skipped);
            assert_eq!(
                diagnostic.source_path.as_deref(),
                Some("assert-comptime.ysa")
            );
        }
    }
}

#[test]
fn comptime_logical_operators_skip_the_undeciding_right_operand() {
    let source = "stopped :: comptime proc() bool {\n    @compileError(\"must not execute\")\n    return true\n}\nChecked :: comptime proc(value: bool) type {\n    skipped := false and stopped()\n    @assert(not skipped)\n    @assert(value or stopped())\n    @assert(value and true)\n    return struct {}\n}\nHolder :: struct { item: Checked(true) }";
    let result = assertion_requests(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[test]
fn comptime_logical_operator_reports_non_bool_operand() {
    let source = "Checked :: comptime proc(value: i32) type {\n    @assert(value and true)\n    return struct {}\n}\nHolder :: struct { item: Checked(2) }";
    let result = assertion_requests(source);
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic
                .message
                .contains("logical `and` requires `bool` operands, but the left operand")
        })
        .required();
    let span = diagnostic.span.required();
    assert_eq!(&source[span.start..span.end], "value and true");
}

#[test]
fn comptime_proc_alias_cycle_is_an_unknown_proc_at_its_use() {
    let source = r"
            First :: Second
            Second :: First

            main :: proc() i32 {
                value : First(i32) = 0
                return value
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownComptimeProc { name }
                if name == "First" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn a_constant_that_calls_a_comptime_proc_reports_why_it_has_no_value() {
    let source = r#"
Point :: struct { x: i32, y: i32 }
checked :: comptime proc(n: i64) i64 {
    match n > 10 {
        true => {
            @compileError("too large")
        }
        false => {}
    }
    return n
}
corner :: comptime proc() Point {
    return Point.{x: 1, y: 2}
}
maybe :: comptime proc() ?Point {
    return Some(corner())
}
none :: comptime proc() ?Point {
    return None
}
TOO_BIG :: checked(20)
WRAPPED :: maybe()
FALLBACK :: none() orelse corner()
square :: proc() i64 {
    return checked(3)
}
"#;
    let analyzed = analyze(&parse(source).module);
    let mut found: Vec<_> = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.span.required_with("diagnostic span");
            (
                span.start,
                diagnostic.message.as_str(),
                &source[span.start..span.end],
            )
        })
        .collect();
    found.sort_unstable();
    let found: Vec<_> = found
        .into_iter()
        .map(|(_, message, text)| (message, text))
        .collect();
    assert_eq!(
        found,
        [
            ("@compileError: too large", "@compileError(\"too large\")"),
            (
                "constant `WRAPPED` evaluated to `Some(.{x: 1, y: 2})`, which a constant cannot hold; a constant holds a number, boolean, string, array, option, type, or tag variant without a payload",
                "maybe()"
            ),
            (
                "constant `FALLBACK` evaluated to a struct value, but its struct type is not known here; declare the type, as in `FALLBACK : Point : ...`",
                "none() orelse corner()"
            ),
            (
                "`checked` is a compile-time procedure returning `i64`, so only compile-time code can call it; call it from a `comptime proc` or from a constant declared outside any procedure, or make `checked` a runtime procedure",
                "checked"
            ),
        ]
    );
}
