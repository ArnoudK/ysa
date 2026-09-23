use super::{Database, RequiredOption};
use crate::{BuildChecks, SourceId};
use ysa_diagnostics::Diagnostic;

fn source(text: &str, limit: u32) -> (Database, SourceId) {
    let mut db = Database::new();
    let root = db.insert_source("nesting.ysa", text);
    let parsed = db.parse(root);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    db.set_build_checks(
        root,
        BuildChecks {
            max_nesting: Some(limit),
            ..BuildChecks::default()
        },
    );
    (db, root)
}

fn assert_violations(text: &str, diagnostics: &[Diagnostic], expected: &[(&str, usize)]) {
    assert_eq!(diagnostics.len(), expected.len(), "{diagnostics:?}");
    for (diagnostic, (keyword, depth)) in diagnostics.iter().zip(expected) {
        let span = diagnostic.span.required();
        assert_eq!(&text[span.start..span.end], *keyword);
        assert_eq!(diagnostic.source_path.as_deref(), Some("nesting.ysa"));
        assert!(
            diagnostic
                .message
                .contains(&format!("nesting depth {depth};")),
            "{diagnostic:?}"
        );
    }
}

#[test]
fn nesting_counts_each_control_body_and_accepts_the_exact_limit() {
    let text = "main :: proc() void { match true { _ => { while :outer false { for 0..<1 |i| { defer { _ = read() catch { give 0 } } } } } } }";
    let (mut db, root) = source(text, 0);
    let bodies = [
        ("match", 1),
        ("while", 2),
        ("for", 3),
        ("defer", 4),
        ("catch", 5),
    ];
    for (limit, expected) in [
        (Some(0), &bodies[..]),
        (Some(3), &bodies[3..]),
        (Some(5), &[]),
        (None, &[]),
    ] {
        db.set_build_checks(
            root,
            BuildChecks {
                max_nesting: limit,
                ..BuildChecks::default()
            },
        );
        assert_violations(text, &db.source_check_diagnostics(root), expected);
    }
}

#[test]
fn nesting_counts_guards_inside_arms_and_headers_outside_bodies() {
    let text = r"main :: proc() void {
        while ready() catch { give false } {}
        for start() catch { give 0 }..<end() catch { give 1 } |i| {}
        match value() catch { give 0 } {
            _ if ready() catch { give true } => { defer {} }
        }
        while false {}
        _ = read() catch { give 0 } catch { give 1 }
    }";
    let (db, root) = source(text, 1);
    assert_violations(
        text,
        &db.source_check_diagnostics(root),
        &[("catch", 2), ("defer", 2)],
    );
}

#[test]
fn nesting_resets_for_generic_methods_and_restores_the_enclosing_depth() {
    let text = r#"Factory :: comptime proc(T: type) type {
        match true {
            _ => {
                Kind :: struct { method :: proc() void { while false {} } }
                while false {}
                return Kind
            }
        }
    }
    test "first" { while false { while false {} } }
    test "second" { while false {} }
    "#;
    let (mut db, root) = source(text, 1);
    let diagnostics = db.source_check_diagnostics(root);
    assert_violations(text, &diagnostics, &[("while", 2), ("while", 2)]);
    db.set_test_entry(root, "second".into());
    assert_eq!(db.source_check_diagnostics(root), diagnostics);
}

#[test]
fn nesting_checks_methods_embedded_in_type_arguments() {
    let ty = "Wrapped(struct { method :: proc() void {\nwhile false { while false {} }\n} })";
    for text in [
        format!("Container :: struct {{ field: {ty} }}"),
        format!("unused :: proc(value: [1]?{ty}) void {{}}"),
        format!("unused :: proc() void {{ value: {ty} = missing }}"),
        format!("Interface :: protocol {{ accept :: proc(value: {ty}) void }}"),
    ] {
        let (db, root) = source(&text, 1);
        assert_violations(&text, &db.source_check_diagnostics(root), &[("while", 2)]);
    }
}
