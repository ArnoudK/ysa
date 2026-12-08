//! Error-node recovery: a broken expression becomes `ExprSyntax::Invalid` and
//! the enclosing node stays in the tree with exactly one diagnostic.

use crate::{ExprSyntax, ItemSyntax, ParseResult, StmtSyntax, TypeSyntax, parse};

/// Parses `body` inside `main` and returns the parse result and its statements.
fn parse_body(body: &str) -> (ParseResult, Vec<StmtSyntax>) {
    let parsed = parse(&format!("main :: proc() {{\n{body}\n}}\n"));
    let Some(ItemSyntax::Proc(main)) = parsed.module.items.first() else {
        panic!("expected main: {:?}", parsed.module.items);
    };
    let statements = main.body.statements.clone();
    (parsed, statements)
}

#[test]
fn binding_with_a_broken_value_keeps_its_name() {
    let (parsed, statements) = parse_body("x := foo.");
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    let [StmtSyntax::Binding(binding)] = statements.as_slice() else {
        panic!("expected binding: {statements:?}");
    };
    assert_eq!(binding.name, "x");
    assert!(matches!(binding.value, ExprSyntax::Invalid(_)));
}

#[test]
fn call_keeps_every_argument_slot() {
    let (parsed, statements) = parse_body("f(a, , b)");
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    let [StmtSyntax::Expr(ExprSyntax::Call(_, args, _))] = statements.as_slice() else {
        panic!("expected call: {statements:?}");
    };
    assert!(matches!(
        args.as_slice(),
        [
            ExprSyntax::Name(_),
            ExprSyntax::Invalid(_),
            ExprSyntax::Name(_)
        ]
    ));
}

#[test]
fn lexer_invalid_tokens_are_reported_once() {
    for body in ["x := 1 + $", "f(a, $, b)", "x := $ y", "return \"open"] {
        let (parsed, statements) = parse_body(body);
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "{body}: {:?}",
            parsed.diagnostics
        );
        assert_eq!(statements.len(), 1, "{body}: {statements:?}");
    }
}

#[test]
fn statements_and_headers_keep_their_node() {
    let (parsed, statements) = parse_body(
        "return foo.\ny = foo.\nmatch {\n_ => {}\n}\nwhile {}\nfor |i| {}\np := Point.{ x: , y: 1 }",
    );
    assert_eq!(parsed.diagnostics.len(), 6, "{:?}", parsed.diagnostics);
    let [
        StmtSyntax::Return {
            value: Some(ExprSyntax::Invalid(_)),
            ..
        },
        StmtSyntax::Assign(assign),
        StmtSyntax::Match(header),
        StmtSyntax::While(condition),
        StmtSyntax::For(source),
        StmtSyntax::Binding(literal),
    ] = statements.as_slice()
    else {
        panic!("expected every statement: {statements:?}");
    };
    assert!(matches!(assign.value, ExprSyntax::Invalid(_)));
    assert!(matches!(header.value, ExprSyntax::Invalid(_)));
    assert_eq!(header.arms.len(), 1);
    assert!(matches!(condition.condition, ExprSyntax::Invalid(_)));
    assert!(matches!(
        source.source,
        crate::ForSourceSyntax::Expr(ExprSyntax::Invalid(_))
    ));
    let ExprSyntax::StructValue(_, fields, _) = &literal.value else {
        panic!("expected struct literal: {:?}", literal.value);
    };
    assert_eq!(fields.len(), 2);
    assert!(matches!(fields[0].value, ExprSyntax::Invalid(_)));
}

#[test]
fn several_errors_each_report_once_and_keep_later_code() {
    let parsed = parse(
        "main :: proc() {\n    a := foo.\n    b := 1 +\n    return bar(, 2)\n    c := 3\n}\nnext :: 4\n",
    );
    assert_eq!(parsed.diagnostics.len(), 3, "{:?}", parsed.diagnostics);
    let [ItemSyntax::Proc(main), ItemSyntax::Const(next)] = parsed.module.items.as_slice() else {
        panic!("expected main and next: {:?}", parsed.module.items);
    };
    assert_eq!(next.name, "next");
    let names: Vec<_> = main
        .body
        .statements
        .iter()
        .filter_map(|statement| match statement {
            StmtSyntax::Binding(binding) => Some(binding.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(main.body.statements.len(), 4);
}

#[test]
fn a_named_array_length_reports_one_error_that_names_the_rule() {
    let (parsed, statements) = parse_body("buffer : [N]u8 = [1, 2]\n    after := 1");
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    assert!(
        parsed.diagnostics[0]
            .to_string()
            .contains("fixed array length must be an integer literal"),
        "{:?}",
        parsed.diagnostics
    );
    assert_eq!(statements.len(), 2, "{statements:?}");
}

#[test]
fn module_constants_take_an_optional_type_and_are_never_reassignable() {
    let parsed = parse("pub MASK : u8 : 0xF0\nNAME : i32 = 1\nnext :: 2\n");
    let [ItemSyntax::Public { item, .. }, ItemSyntax::Const(next)] = parsed.module.items.as_slice()
    else {
        panic!("unexpected items: {:?}", parsed.module.items);
    };
    let ItemSyntax::Const(mask) = item.as_ref() else {
        panic!("expected a public constant");
    };
    assert!(mask.ty.is_some());
    assert_eq!(next.name, "next");
    assert!(next.ty.is_none());
    let messages: Vec<_> = parsed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(
        messages,
        ["module declarations cannot be reassigned; write `NAME : T : value` for a typed constant"]
    );
}

#[test]
fn a_tag_variant_without_a_type_carries_no_payload() {
    let parsed = parse("Mode :: tag {\n    render,\n    sized: u32,\n    check\n}\n");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let [ItemSyntax::Tag(tag)] = parsed.module.items.as_slice() else {
        panic!("unexpected items: {:?}", parsed.module.items);
    };
    let payloads: Vec<_> = tag
        .variants
        .iter()
        .map(|variant| match &variant.ty {
            TypeSyntax::Named { name, .. } => name.as_str(),
            other => panic!("unexpected payload {other:?}"),
        })
        .collect();
    assert_eq!(payloads, ["void", "u32", "void"]);

    let broken = parse("Mode :: tag {\n    render check\n}\n");
    let messages: Vec<_> = broken
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(
        messages,
        ["expected `,`, `:` and a payload type, or `}` after variant name"]
    );
}

#[test]
fn statements_on_one_line_need_a_separator() {
    for (body, at) in [
        ("@assert(false) return", "return"),
        ("x := []u8(5)", "u8"),
        ("defer { first() second() }", "second"),
    ] {
        let source = format!("main :: proc() {{\n{body}\n}}\n");
        let parsed = parse(&source);
        let [diagnostic] = parsed.diagnostics.as_slice() else {
            panic!("{body}: {:?}", parsed.diagnostics);
        };
        let Some(span) = diagnostic.span else {
            panic!("{body}: {diagnostic:?}");
        };
        assert!(
            diagnostic
                .message
                .starts_with("expected a new line or `}` after this statement"),
            "{body}: {diagnostic:?}"
        );
        assert_eq!(&source[span.start..span.end], at, "{body}");
    }
    let (parsed, statements) = parse_body("first()\nsecond()");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(statements.len(), 2);
}
