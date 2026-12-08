use crate::parse;
use ysa_diagnostics::{DiagnosticKind, SourceLocation, Span};

#[test]
fn primitive_type_names_cannot_be_redeclared() {
    for text in [
        "usize :: 1",
        "main :: proc(isize: i32) void {}",
        "test \"unused\" { u8 :: 2 }",
        "Kind :: struct { bool :: proc() void {} }",
    ] {
        let result = parse(text);
        assert_eq!(result.diagnostics.len(), 1, "{result:?}");
        let diagnostic = &result.diagnostics[0];
        let DiagnosticKind::ShadowedBuiltinType { name } = &diagnostic.kind else {
            panic!("{diagnostic:?}");
        };
        let Some(span) = diagnostic.span else {
            panic!("{diagnostic:?}");
        };
        assert_eq!(&text[span.start..span.end], name);
    }
    assert!(
        parse("Kind :: struct { usize: u64 }\nmain :: proc() void { while :isize false {} }")
            .diagnostics
            .is_empty()
    );
}

#[test]
fn shadowing_rejects_each_binding_form_at_both_declarations() {
    for (outer, inner) in [
        ("name :: 1", "unused :: proc(name: i32) void {}"),
        ("unused :: proc(name: i32) void {", "name := 2 }"),
        ("unused :: proc() void { name :: 1", "name : i32 = 2 }"),
        ("unused :: proc(name: i32) void {", "for 0..<2 |name| {} }"),
        (
            "unused :: proc(name: i32) void {",
            "match value { Some(.item |{field: name}|) => {} } }",
        ),
        (
            "unused :: proc(name: i32) void {",
            "_ = read() catch |name| { give 0 } }",
        ),
        (
            "unused :: proc(name: i32) void {",
            "while false { name :: 2 } }",
        ),
        ("unused :: proc(name: i32) void {", "defer { name :: 2 } }"),
        ("name :: 1", "Container :: struct { name :: 2 }"),
        ("name :: 1", "Interface :: protocol { name :: proc() void }"),
        (
            "unused :: proc() void { while :name false {",
            "for :name 0..<1 |_| {} } }",
        ),
        (
            "name :: 1",
            "Interface :: protocol { method :: proc(name: i32) void }",
        ),
        (
            "name :: 1",
            "signature :: @extern(.c, \"f\", proc(name: i32) void)",
        ),
        ("name :: 1", "test \"unselected\" { name :: 2 }"),
    ] {
        let text = format!("{outer}\n{inner}");
        let result = parse(&text);
        assert_eq!(
            result.diagnostics.len(),
            1,
            "{text}: {:?}",
            result.diagnostics
        );
        let first = text
            .find("name")
            .unwrap_or_else(|| panic!("missing outer name"));
        let last = text
            .rfind("name")
            .unwrap_or_else(|| panic!("missing inner name"));
        let diagnostic = &result.diagnostics[0];
        assert_eq!(diagnostic.span, Some(Span::new(last, last + 4)), "{text}");
        assert_eq!(
            diagnostic.kind,
            DiagnosticKind::ShadowedName {
                name: "name".into(),
                previous: Span::new(first, first + 4),
                location: SourceLocation::after_prefix(&text[..first]),
                in_pattern: inner.starts_with("match"),
            },
            "{text}"
        );
    }
}

#[test]
fn a_match_pattern_that_names_a_constant_suggests_a_guard() {
    let result = parse(
        "LIMIT :: 3\nread :: proc(value: i32) i32 {\n    match value {\n        LIMIT => { return 1 }\n        _ => { return 0 }\n    }\n}\n",
    );
    let messages: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "match pattern `LIMIT` binds a new name, which shadows the declaration at 1:1; to compare with `LIMIT`, bind another name and add a guard, as in `other if other == LIMIT`"
        ]
    );
}

#[test]
fn shadowing_checks_forward_declarations_guards_and_embedded_generic_methods() {
    let text = r"
        Factory :: comptime proc(T: type) type {
            return struct { method :: proc(T: i32) void {} }
        }
        Container :: struct {
            field: Wrapped(struct { method :: proc(later: i32) void {} })
        }
        unused :: proc() void {
            match true {
                captured if ready() catch {
                    captured :: false
                    give captured
                } => {}
            }
        }
        later :: 1
    ";
    let result = parse(text);
    let names: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| match &diagnostic.kind {
            DiagnosticKind::ShadowedName { name, .. } => name.as_str(),
            other => panic!("unexpected diagnostic: {other:?}"),
        })
        .collect();
    assert_eq!(names, ["T", "later", "captured"]);
}

#[test]
fn sibling_scopes_fields_labels_and_initializer_scopes_do_not_shadow() {
    let text = r#"
        First :: struct { value: i32, method :: proc(value: i32) void {} }
        Second :: struct { value: i32, method :: proc(value: i32) void {} }
        main :: proc() void {
            item :: read() catch {
                item :: 0
                give item
            }
            while :item false { temporary :: 1 }
            while :item false {
                Nested :: struct { method :: proc() void { while :item false {} } }
                _ = read() catch {
                    while :item false {}
                    give 0
                }
            }
            defer { temporary :: 1 }
            for 0..<1 |index| {}
            for values |index, _| {}
            match value { Some(captured) => {} None => { captured :: 0 } }
            _ = read() catch |err| { give 0 }
            _ = read() catch |err| { give 0 }
            temporary :: 0
            temporary = 1
        }
        test "first" { local :: 0 }
        test "second" { local :: 0 }
    "#;
    let result = parse(text);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}
