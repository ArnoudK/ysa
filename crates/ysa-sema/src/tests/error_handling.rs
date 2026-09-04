use super::helpers::*;
use crate::*;

#[test]
fn analyzes_error_declarations_and_bare_error_values() {
    let source = r"
            MyError :: error {
                not_found,
                bad_input,
            }

            main :: proc() MyError {
                return MyError.not_found
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );

    let Decl::Struct(error_set) = &analyzed.module.decls[0] else {
        panic!("expected error decl");
    };
    assert!(matches!(error_set.kind, AggregateKind::Tag));
    assert!(error_set.fields.iter().all(|field| field.ty == Type::Unit));

    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Return {
        value: Some(value), ..
    } = &main.body.statements[0]
    else {
        panic!("expected return");
    };
    assert!(matches!(
        value.kind,
        ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            value: None,
        } if tag_name == "MyError" && variant_name == "not_found"
    ));
}
#[test]
fn analyzes_error_union_wrapping_and_matching() {
    let source = r"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            main :: proc() i32 {
                result : MyError!i32 = parse(false)
                match result {
                    .err |err| => {
                        match err {
                            .not_found => {
                                return 42
                            }
                        }
                    }
                    .ok |value| => {
                        return value
                    }
                }
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn analyzes_try_and_catch_give() {
    let source = r"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            wrap :: proc(flag: bool) MyError!i32 {
                value := try parse(flag)
                return value + 1
            }

            main :: proc() i32 {
                value := wrap(false) catch |err| {
                    match err {
                        .not_found => {
                            give 42
                        }
                    }
                }
                return value
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn analyzes_try_against_current_proc_not_sibling_proc_in_same_container() {
    let source = r"
            MyError :: error {
                not_found,
            }

            helper :: proc() i32 {
                return 0
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            wrap :: proc(flag: bool) MyError!i32 {
                value := try parse(flag)
                return value
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_give_outside_catch() {
    let source = r"
            main :: proc() i32 {
                give 1
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(analyzed.diagnostics.iter().any(|diag| {
        diag.message
            .contains("`give` is only valid inside `catch` blocks")
    }));
}
#[test]
fn analyzes_orelse() {
    let source = r"
            main :: proc() i32 {
                maybe : ?i32 = None
                value := maybe orelse 2
                return value
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_try_catch_orelse_diagnostics_are_structured() {
    let source = r"
            MyError :: error {
                bad,
            }

            OtherError :: error {
                bad,
            }

            parse :: proc() MyError!i32 {
                return MyError.bad
            }

            parse_other :: proc() OtherError!i32 {
                return OtherError.bad
            }

            option_args :: proc() void {
                _value := Some()
            }

            try_error_mismatch :: proc() MyError!i32 {
                value := try parse_other()
                return value
            }

            try_without_error_return :: proc() i32 {
                value := try parse()
                return value
            }

            try_non_error_union :: proc() MyError!i32 {
                value := try 1
                return value
            }

            orelse_non_option :: proc() i32 {
                value := 1 orelse 2
                return value
            }

            catch_non_error_union :: proc() i32 {
                value := 1 catch |_| {
                    give 2
                }
                return value
            }

            catch_without_give_or_return :: proc() i32 {
                value := parse() catch |err| {
                    _fallback := 2
                }
                return value
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert_invalid_try_catch_orelse_diagnostics(&analyzed.diagnostics);
}
#[test]
fn diagnoses_error_union_argument_use_with_try_catch_match_guidance() {
    let source = r"
            MyError :: error {
                bad,
            }

            parse :: proc() MyError!i32 {
                return MyError.bad
            }

            takes :: proc(value: i32) void {}

            main :: proc() void {
                takes(parse())
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(analyzed.diagnostics.iter().any(|diag| {
        diag.message
            .contains("Handle the error union with `try`, `catch`, or `match`")
    }));
}
#[test]
fn diagnoses_unhandled_error_union_binding_with_guidance() {
    let source = r"
            MyError :: error {
                bad,
            }

            parse :: proc() MyError!i32 {
                return MyError.bad
            }

            main :: proc() void {
                value : i32 = parse()
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(analyzed.diagnostics.iter().any(|diag| {
        diag.message
            .contains("Handle the error union with `try`, `catch`, or `match`")
    }));
}
