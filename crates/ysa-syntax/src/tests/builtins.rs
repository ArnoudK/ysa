use crate::parse;
use ysa_diagnostics::DiagnosticKind;

#[test]
fn unknown_builtins_are_located_errors_with_a_fix() {
    let source = "main :: proc() void {\n    @panic(\"boom\")\n    x : @atomc(i32) = 0\n    y :: @asrt(true)\n    z :: @__type_expr(i32)\n}\n";
    let result = parse(source);
    let found: Vec<_> = result
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match (&diagnostic.kind, diagnostic.span) {
            (DiagnosticKind::UnknownBuiltin { name, hint }, Some(span)) => Some((
                name.as_str(),
                hint.as_deref(),
                &source[span.start..span.end],
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "panic",
                Some("stop with a message using `@assert(false, \"message\")`"),
                "@panic"
            ),
            ("atomc", Some("did you mean `@atomic`?"), "@atomc"),
            ("asrt", Some("did you mean `@assert`?"), "@asrt"),
            ("__type_expr", None, "@__type_expr"),
        ]
    );
    assert_eq!(
        result.diagnostics.len(),
        found.len(),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn only_directive_builtins_can_appear_at_the_top_level() {
    let source = "@assert(true)\n@link(@systemLibrary(\"m\"))\nmain :: proc() void {}\n";
    let result = parse(source);
    let [diagnostic] = result.diagnostics.as_slice() else {
        panic!("expected one diagnostic: {:?}", result.diagnostics);
    };
    let Some(span) = diagnostic.span else {
        panic!("diagnostic must carry a location");
    };
    assert_eq!(&source[span.start..span.end], "@assert(true)");
    assert!(
        diagnostic
            .message
            .contains("only `@export`, `@globalAsm`, and `@link` calls")
    );
}
