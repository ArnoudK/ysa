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
    assert!(matches!(error_set.kind, AggregateKind::Tag(None)));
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
    assert_diagnostics(
        &analyzed.diagnostics,
        &[
            DiagnosticKind::OptionSomeArgumentCountMismatch { actual: 0 },
            DiagnosticKind::TryErrorTypeMismatch {
                actual_error: "OtherError".into(),
                return_error: "MyError".into(),
            },
            DiagnosticKind::TryRequiresErrorUnionReturn,
            DiagnosticKind::TryRequiresErrorUnion {
                actual: "untyped int".into(),
            },
            DiagnosticKind::OrElseRequiresOption {
                actual: "untyped int".into(),
            },
            DiagnosticKind::CatchRequiresErrorUnion {
                actual: "untyped int".into(),
            },
            DiagnosticKind::CatchBlockMustGiveOrReturn,
        ],
    );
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
