use crate::{BinaryOpSyntax, ExprSyntax, ItemSyntax, StmtSyntax, parse};

/// Parses `main :: proc() void { x := <expr> }` and returns the bound expression.
fn bound_expr(expr: &str) -> ExprSyntax {
    let result = parse(&format!("main :: proc() void {{\n    x := {expr}\n}}"));
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let Some(ItemSyntax::Proc(main)) = result.module.items.first() else {
        panic!("expected main proc");
    };
    let Some(StmtSyntax::Binding(binding)) = main.body.statements.first() else {
        panic!("expected binding");
    };
    binding.value.clone()
}

/// Renders the tree with `[...]` for every operator node and `(...)` only for
/// written groups, so a test sees both the association and the group nodes.
fn shape(expr: &ExprSyntax) -> String {
    match expr {
        ExprSyntax::Name(name) => name.name.clone(),
        ExprSyntax::Int(value, _) => value.to_string(),
        ExprSyntax::Group(inner, _) => format!("({})", shape(inner)),
        ExprSyntax::Neg(inner, _) => format!("[-{}]", shape(inner)),
        ExprSyntax::Field(base, field) => format!("[{}.{}]", shape(base), field.name),
        ExprSyntax::Call(callee, args, _) => {
            let args: Vec<String> = args.iter().map(shape).collect();
            format!("[{}({})]", shape(callee), args.join(", "))
        }
        ExprSyntax::OrElse(value, fallback, _) => {
            format!("[{} orelse {}]", shape(value), shape(fallback))
        }
        ExprSyntax::Logical(lhs, op, rhs, _) => {
            format!("[{} {} {}]", shape(lhs), op.keyword(), shape(rhs))
        }
        ExprSyntax::Binary(lhs, op, rhs, _) => {
            let op = match op {
                BinaryOpSyntax::Add => "+",
                BinaryOpSyntax::Sub => "-",
                BinaryOpSyntax::Mul => "*",
                BinaryOpSyntax::Eq => "==",
                other => panic!("unexpected operator in grouping test: {other:?}"),
            };
            format!("[{} {op} {}]", shape(lhs), shape(rhs))
        }
        other => panic!("unexpected expression in grouping test: {other:?}"),
    }
}

#[test]
fn parentheses_override_operator_precedence_and_association() {
    assert_eq!(shape(&bound_expr("a + b * c")), "[a + [b * c]]");
    assert_eq!(shape(&bound_expr("(a + b) * c")), "[([a + b]) * c]");
    assert_eq!(shape(&bound_expr("a - (b - c)")), "[a - ([b - c])]");
    assert_eq!(shape(&bound_expr("(a or b) and c")), "[([a or b]) and c]");
    assert_eq!(shape(&bound_expr("-(a - b)")), "[-([a - b])]");
}

#[test]
fn a_group_is_a_postfix_base_and_may_span_lines() {
    assert_eq!(shape(&bound_expr("(p).x")), "[(p).x]");
    assert_eq!(shape(&bound_expr("(f)(1)")), "[(f)(1)]");
    assert_eq!(shape(&bound_expr("(a orelse b).x")), "[([a orelse b]).x]");
    assert_eq!(
        shape(&bound_expr("(a orelse b) + 1")),
        "[([a orelse b]) + 1]"
    );
    assert_eq!(shape(&bound_expr("((a))")), "((a))");
    assert_eq!(shape(&bound_expr("(\n        a + b\n    )")), "([a + b])");
}

#[test]
fn group_span_covers_both_parentheses() {
    let source = "main :: proc() void {\n    x := (a + b) * c\n}";
    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let expr = bound_expr("(a + b) * c");
    let ExprSyntax::Binary(lhs, BinaryOpSyntax::Mul, _, _) = expr else {
        panic!("expected `*`: {expr:?}");
    };
    let ExprSyntax::Group(_, span) = lhs.as_ref() else {
        panic!("expected a group: {lhs:?}");
    };
    assert_eq!(&source[span.start..span.end], "(a + b)");
    let whole = crate::syntax_expr_span(&bound_expr("(a + b) * c"));
    assert_eq!(&source[whole.start..whole.end], "(a + b) * c");
}

#[test]
fn a_group_condition_is_not_taken_as_a_tag_payload() {
    let result =
        parse("main :: proc() void {\n    while (state.ready) {\n        stop()\n    }\n}");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let Some(ItemSyntax::Proc(main)) = result.module.items.first() else {
        panic!("expected main proc");
    };
    let Some(StmtSyntax::While(while_stmt)) = main.body.statements.first() else {
        panic!("expected while: {:?}", main.body.statements);
    };
    assert_eq!(shape(&while_stmt.condition), "([state.ready])");
    assert_eq!(while_stmt.body.statements.len(), 1);
}

#[test]
fn an_unclosed_group_reports_one_error_and_keeps_the_next_statement() {
    let result = parse("main :: proc() i32 {\n    a := (2 + 3\n    return a\n}");
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    assert!(
        result.diagnostics[0].to_string().contains("expected `)`"),
        "{:?}",
        result.diagnostics
    );
    let Some(ItemSyntax::Proc(main)) = result.module.items.first() else {
        panic!("expected main proc");
    };
    let [StmtSyntax::Binding(binding), StmtSyntax::Return { .. }] = main.body.statements.as_slice()
    else {
        panic!("expected binding and return: {:?}", main.body.statements);
    };
    assert_eq!(binding.name, "a");
    assert!(matches!(binding.value, ExprSyntax::Invalid(_)));
}
