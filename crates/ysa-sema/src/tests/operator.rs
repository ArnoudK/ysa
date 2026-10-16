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
fn typechecks_checked_wrapping_and_bitwise_binary_ops() {
    let source = r"
            main :: proc() i32 {
                value : i32 : 1 + 2 * 3
                wrap : i32 : value +% 1
                mask : i32 : wrap bAnd 7
                return mask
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
}
#[test]
fn typechecks_explicit_float_operators() {
    let source = r"
            main :: proc() bool {
                value : f64 = 1.5 +. 2.5 *. 2.0
                return value ==. 6.5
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
                invalid_bitwise :: true & false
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
fn typechecks_explicit_atomic_operations() {
    let source = r"
        main :: proc() i32 {
            value : mut @atomic(i32) = @atomicInit(i32, 1)
            first : i32 = @atomicFetchAdd(^value, 2, .relaxed)
            observed : i32 = @atomicCompareExchange(^value, 3, 7, .acq_rel, .acquire)
            @atomicStore(^value, 9, .release)
            return @atomicLoad(^value, .acquire) + first + observed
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
