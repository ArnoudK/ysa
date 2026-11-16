use crate::{ItemSyntax, StmtSyntax, TypeSyntax, parse};

/// Trailing-comma flags of `main`'s parameters and of an identical proc type in `holder`.
fn trailing_commas(params: &str) -> (bool, bool) {
    let source = format!(
        "main :: proc{params} void {{}}\nholder :: proc() void {{\n    callback : proc{params} void : main\n}}"
    );
    let result = parse(&source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let [ItemSyntax::Proc(main), ItemSyntax::Proc(holder)] = result.module.items.as_slice() else {
        panic!("expected main and holder procs");
    };
    let Some(StmtSyntax::Binding(binding)) = holder.body.statements.first() else {
        panic!("expected binding");
    };
    let Some(TypeSyntax::Proc {
        params_trailing_comma,
        ..
    }) = &binding.ty
    else {
        panic!("expected proc type: {:?}", binding.ty);
    };
    (main.params_trailing_comma, *params_trailing_comma)
}

#[test]
fn separating_commas_are_not_trailing_commas() {
    assert_eq!(trailing_commas("(a: i32, b: i32)"), (false, false));
    assert_eq!(trailing_commas("(a: i32,\n    b: i32)"), (false, false));
    assert_eq!(trailing_commas("()"), (false, false));
}

#[test]
fn a_comma_directly_before_the_closing_paren_is_trailing() {
    assert_eq!(trailing_commas("(a: i32,)"), (true, true));
    assert_eq!(trailing_commas("(a: i32, b: i32,)"), (true, true));
    assert_eq!(
        trailing_commas("(\n    a: i32,\n    b: i32,\n)"),
        (true, true)
    );
}
