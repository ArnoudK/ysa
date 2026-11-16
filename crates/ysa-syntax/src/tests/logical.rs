use crate::{BinaryOpSyntax, ExprSyntax, ItemSyntax, LogicalOpSyntax, StmtSyntax, parse};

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

/// Renders the tree with explicit grouping so shape assertions stay readable.
fn shape(expr: &ExprSyntax) -> String {
    match expr {
        ExprSyntax::Name(name) => name.name.clone(),
        ExprSyntax::Bool(value, _) => value.to_string(),
        ExprSyntax::Not(inner, _) => format!("(not {})", shape(inner)),
        ExprSyntax::Logical(lhs, op, rhs, _) => {
            format!("({} {} {})", shape(lhs), op.keyword(), shape(rhs))
        }
        ExprSyntax::Binary(lhs, BinaryOpSyntax::Eq, rhs, _) => {
            format!("({} == {})", shape(lhs), shape(rhs))
        }
        other => panic!("unexpected expression in logical test: {other:?}"),
    }
}

#[test]
fn and_binds_tighter_than_or_and_both_associate_left() {
    assert_eq!(shape(&bound_expr("a or b and c")), "(a or (b and c))");
    assert_eq!(shape(&bound_expr("a and b or c")), "((a and b) or c)");
    assert_eq!(shape(&bound_expr("a and b and c")), "((a and b) and c)");
    assert_eq!(shape(&bound_expr("a or b or c")), "((a or b) or c)");
}

#[test]
fn comparisons_and_not_bind_tighter_than_logical_operators() {
    assert_eq!(
        shape(&bound_expr("a == b and not c")),
        "((a == b) and (not c))"
    );
    assert_eq!(shape(&bound_expr("not a or b")), "((not a) or b)");
}

#[test]
fn logical_span_covers_both_operands_and_allows_line_break_after_operator() {
    let expr = bound_expr("left and\n        right");
    let ExprSyntax::Logical(_, LogicalOpSyntax::And, _, span) = expr else {
        panic!("expected `and`: {expr:?}");
    };
    let source = "main :: proc() void {\n    x := left and\n        right\n}";
    assert_eq!(&source[span.start..span.end], "left and\n        right");
}
