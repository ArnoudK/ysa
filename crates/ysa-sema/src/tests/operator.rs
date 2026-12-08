use super::helpers::*;
use crate::*;

#[test]
fn call_argument_count_diagnostics_are_structured() {
    let source = r#"
            add :: proc(left: i32, right: i32) i32 {
                return left + right
            }

            Pair :: struct {
                left : i32,

                get :: proc(self: Pair, fallback: i32) i32 {
                    return self.left
                }
            }

            c_add :: @extern(.c, "add", proc(left: i32, right: i32) i32)

            main :: proc() i32 {
                pair : Pair = Pair.{ left: 1 }
                a :: add(1)
                b :: pair.get()
                c :: c_add(1)
                return a + b + c
            }
        "#;

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::CallArgumentCountMismatch {
                callable: CallableKind::Proc,
                name: Some(name),
                expected: 2,
                actual: 1,
            } if name == "add" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::CallArgumentCountMismatch {
                callable: CallableKind::Method,
                name: Some(name),
                expected: 1,
                actual: 0,
            } if name == "get" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::CallArgumentCountMismatch {
                callable: CallableKind::ExternProc,
                name: None,
                expected: 2,
                actual: 1,
            } if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_plain_float_operators() {
    let source = r"
            main :: proc() bool {
                value : f32 = 1.0 + 2.0
                return value == 3.0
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
            DiagnosticKind::IntegerArithmeticRequiresInteger if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::PlainComparisonDoesNotCompareFloats if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_float_operators_for_integers() {
    let source = r"
            main :: proc() bool {
                value : i32 : 1 +. 2
                return value ==. 3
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
            DiagnosticKind::FloatOperatorRequiresFloat if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::FloatComparisonRequiresFloat if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_operator_diagnostics_are_structured() {
    let source = r#"
            main :: proc(text: string) bool {
                incompatible_add :: text + 1
                invalid_bitwise :: true bAnd false
                invalid_compare :: text < "b"
                ordered_bool :: true < false
                div_zero :: 1 / 0
                rem_zero :: 1 % 0
                overflow :: 9223372036854775807 + 1
                minimum :: -9223372036854775807 - 1
                negated_minimum :: -minimum
                return incompatible_add == invalid_bitwise
            }
        "#;

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OperatorOperandsIncompatible { left, right }
                if left == "string" && right == "untyped int" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ComparisonRequiresIntegerOrBool if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OrderedComparisonRequiresNumeric if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ConstIntDivideByZero if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ConstIntModuloByZero if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ConstIntOperationOverflowOrInvalid if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.kind,
                DiagnosticKind::ConstIntOperationOverflowOrInvalid
            ) && diagnostic
                .span
                .is_some_and(|span| &source[span.start..span.end] == "-")
        }),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ComparisonOperandsUntyped if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn analyzes_logical_not_and_rotate_operators() {
    let source = r"
            main :: proc() i32 {
                flag :: not false
                left :: 1 bRotL 3
                right :: 8 bRotR 2
                match flag {
                    true => {
                        return left + right
                    }
                    false => {
                        return 0
                    }
                }
            }
        ";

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

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected flag binding");
    };
    assert!(matches!(value.kind, ExprKind::Not(_)));
    assert_eq!(value.ty, Type::Bool);
}
#[test]
fn diagnoses_invalid_atomic_types_and_orderings_at_the_argument() {
    let source = r#"
        main :: proc() {
            text : mut @atomic(string) = @atomicInit(string, "bad")
            value : mut @atomic(i32) = @atomicInit(i32, 1)
            loaded : i32 = @atomicLoad(^value, .release)
            @atomicStore(^value, 2, .acquire)
            old : i32 = @atomicCompareExchange(^value, 1, 2, .release, .acquire)
        }
    "#;
    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    let atomic_errors = analyzed
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                diagnostic.kind,
                DiagnosticKind::BuiltinArgumentExpectationMismatch { .. }
            ) && diagnostic.span.is_some()
        })
        .count();
    assert!(atomic_errors >= 4, "{:?}", analyzed.diagnostics);
}
#[test]
fn diagnoses_unsupported_atomic_storage_in_declared_types() {
    let source = r"
        Holder :: struct {
            value: @atomic(f64),
        }

        inspect :: proc(value: @atomic(string)) @atomic(GC) {
            return value
        }
    ";
    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    let invalid_storage = analyzed
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                &diagnostic.kind,
                DiagnosticKind::BuiltinArgumentExpectationMismatch {
                    builtin,
                    expectation,
                } if builtin == "@atomic"
                    && expectation == "an integer, boolean, or pointer type"
            ) && diagnostic.span.is_some()
        })
        .count();
    assert!(invalid_storage >= 3, "{:?}", analyzed.diagnostics);
}

#[test]
fn logical_operators_require_bool_operands_on_each_side() {
    let source = r"
            main :: proc() void {
                _left := 1 and true
                _right := true or 2
            }
        ";
    let analyzed = analyze(&parse(source).module);
    for expected_side in ["left", "right"] {
        assert!(
            analyzed.diagnostics.iter().any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::LogicalOperatorRequiresBool { side, actual, .. }
                    if side == expected_side
                        && actual == "untyped int"
                        && diagnostic.span.is_some_and(|span| &source[span.start..span.end] == if expected_side == "left" { "1" } else { "2" })
            )),
            "{:?}",
            analyzed.diagnostics
        );
    }
}

#[test]
fn logical_constants_fold_by_the_short_circuit_rule() {
    let source = r"
            unknown :: proc() bool { return true }
            main :: proc() void {
                _and :: false and unknown()
                _or :: true or unknown()
                _both :: true and false
                _open := true and unknown()
            }
        ";
    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Some(Decl::Proc(main)) = analyzed.module.decls.get(1) else {
        panic!("expected main proc");
    };
    let folded: Vec<Option<Value>> = main
        .body
        .statements
        .iter()
        .map(|statement| match statement {
            Stmt::Bind { value, .. } => {
                assert!(matches!(value.kind, ExprKind::Logical(..)), "{value:?}");
                assert_eq!(value.ty, Type::Bool);
                value.const_value.clone()
            }
            other => panic!("expected binding: {other:?}"),
        })
        .collect();
    assert_eq!(
        folded,
        [
            Some(Value::Bool(false)),
            Some(Value::Bool(true)),
            Some(Value::Bool(false)),
            None,
        ]
    );
}

#[test]
fn not_equal_negates_equality_and_a_bad_comparison_is_one_error() {
    let source = r"
Color :: tag { red: void, green: void }
LIMIT :: 3
FOLDED :: LIMIT != 4
main :: proc(color: Color, half: f64) bool {
    match color == Color.red {
        true => { return half !=. 0.5 }
        false => { return FOLDED }
    }
}
";
    let analyzed = analyze(&parse(source).module);
    let found: Vec<_> = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let text = diagnostic
                .span
                .map_or("", |span| &source[span.start..span.end]);
            (diagnostic.message.as_str(), text)
        })
        .collect();
    assert_eq!(
        found,
        [(
            "comparison operators require integer operands or bool equality",
            "color == Color.red"
        )]
    );
    let folded = analyzed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Const(decl) if decl.name.as_ref() == "FOLDED" => {
                Some(decl.value.const_value.clone())
            }
            _ => None,
        })
        .required_with("FOLDED is analyzed");
    assert_eq!(folded, Some(Value::Bool(true)));
}
