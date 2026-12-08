use super::helpers::*;
use crate::*;

#[test]
fn analyzes_while_statements_with_bool_conditions() {
    let source = r"
            main :: proc() i32 {
                count : i32 = 0
                keep_going : bool = true
                while keep_going {
                    count = count + 1
                    keep_going = false
                }
                return count
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::While(while_stmt) = &main.body.statements[2] else {
        panic!("expected while");
    };
    assert_eq!(while_stmt.condition.ty, Type::Bool);
    assert!(matches!(while_stmt.condition.kind, ExprKind::Name(_)));
    assert_eq!(while_stmt.condition.const_value, None);
    assert_eq!(while_stmt.body.statements.len(), 2);
}
#[test]
fn invalid_block_control_diagnostics_are_structured() {
    let source = r"
            main :: proc(args: []string) i32 {
                match true {
                    true => {
                        return 1
                    }
                }
                for args |a, b, c| {
                }
                for 0..<3 |index, item| {
                }
                for 1 |item| {
                }
                while 1 {
                }
                break
                continue
                give 1
                return 0
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::NonExhaustiveMatch if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidForBindingCount {
                source: ForSourceKind::Slice,
            } if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidForBindingCount {
                source: ForSourceKind::Range,
            } if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidForSource { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::WhileConditionTypeMismatch { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BreakOutsideLoop if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ContinueOutsideLoop if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::GiveOutsideCatch if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn explicit_control_flow_rules_are_structured() {
    let missing_return = analyze(&parse("main :: proc() i32 {}\n").module);
    assert!(missing_return.diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::MissingReturn { expected }
            if expected == "i32" && diagnostic.span.is_some()
    )));

    let unreachable = analyze(
        &parse(
            r"
                main :: proc() i32 {
                    return 1
                    _ = 2
                }
            ",
        )
        .module,
    );
    assert!(unreachable.diagnostics.iter().any(|diagnostic| matches!(
        diagnostic.kind,
        DiagnosticKind::UnreachableCode if diagnostic.span.is_some()
    )));

    let discarded = analyze(
        &parse(
            r"
                value :: proc() i32 { return 1 }
                main :: proc() { value() }
            ",
        )
        .module,
    );
    assert!(discarded.diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::DiscardedValue { actual }
            if actual == "i32" && diagnostic.span.is_some()
    )));

    let explicit_discard = analyze(
        &parse(
            r"
                value :: proc() i32 { return 1 }
                main :: proc() { _ = value() }
            ",
        )
        .module,
    );
    assert!(
        explicit_discard.diagnostics.is_empty(),
        "{:?}",
        explicit_discard.diagnostics
    );
    let Decl::Proc(main) = &explicit_discard.module.decls[1] else {
        panic!("expected main procedure");
    };
    assert!(matches!(main.body.statements[0], Stmt::Discard(_)));
}
#[test]
fn defer_rejects_control_transfer_and_constant_shifts_are_checked() {
    for cleanup in ["defer", "errdefer"] {
        let deferred_return = analyze(
            &parse(
                r"
                main :: proc() i32 {
                    defer { return 1 }
                    return 0
                }
            "
                .replace("defer", cleanup)
                .as_str(),
            )
            .module,
        );
        assert!(
            deferred_return
                .diagnostics
                .iter()
                .any(|diagnostic| matches!(
                    &diagnostic.kind,
                    DiagnosticKind::ControlFlowInDefer { keyword }
                        if keyword == "return" && diagnostic.span.is_some()
                ))
        );
    }

    let invalid_shift = analyze(
        &parse(
            r"
                main :: proc() u8 {
                    return 1 bShl 8
                }
            ",
        )
        .module,
    );
    assert!(invalid_shift.diagnostics.iter().any(|diagnostic| matches!(
        diagnostic.kind,
        DiagnosticKind::InvalidShiftCount { count: 8, width: 8 }
            if diagnostic.span.is_some()
    )));
}
#[test]
fn cleanup_owns_its_loops_and_catch_blocks_but_cannot_jump_out() {
    let allowed = analyze_clean_parse(
        r"
                Failure :: error { bad }
                fail :: proc() Failure!void { return Failure.bad }

                main :: proc(limit: u8) u8 {
                    defer {
                        for :inner 0..<limit |_| {
                            fail() catch |_| { give }
                            break :inner
                        }
                    }
                    return limit
                }
            ",
    );
    assert!(allowed.diagnostics.is_empty(), "{:?}", allowed.diagnostics);

    let escaping = analyze_clean_parse(
        r"
                Failure :: error { bad }
                fail :: proc() Failure!void { return Failure.bad }

                main :: proc(limit: u8) u8 {
                    while :outer limit > 0 {
                        defer {
                            break
                            for 0..<limit |_| { break :outer }
                            fail() catch |_| { return 1 }
                        }
                    }
                    value :: fail() catch |_| {
                        defer { give }
                        give
                    }
                    return 0
                }
            ",
    );
    let keywords = escaping
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match &diagnostic.kind {
            DiagnosticKind::ControlFlowInDefer { keyword } => Some(keyword.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        keywords,
        ["break", "return", "give"],
        "{:?}",
        escaping.diagnostics
    );
    assert!(escaping.diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::UnknownLoopLabel { label, .. } if label == "outer"
    )));
}

#[test]
fn void_calls_are_only_statements() {
    let analyzed = analyze_clean_parse(
        r"
                Failure :: error { bad }
                fail :: proc() Failure!void { return Failure.bad }
                noop :: proc() void { return }
                twice :: proc() void { return noop() }
                take :: proc(value: i32) void { return }

                main :: proc() u8 {
                    noop()
                    fail() catch |_| { give noop() }
                    kept :: noop()
                    _ = noop()
                    take(noop())
                    return 0
                }
            ",
    );
    let uses = analyzed
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match &diagnostic.kind {
            DiagnosticKind::VoidValue { usage } if diagnostic.span.is_some() => Some(usage.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        uses,
        [
            VoidValueUse::Jump("return".to_string()),
            VoidValueUse::Jump("give".to_string()),
            VoidValueUse::Binding("kept".to_string()),
            VoidValueUse::Discard,
            VoidValueUse::Operand,
        ],
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn while_true_leaves_only_through_a_break_that_names_it() {
    let unreachable_after = |source: &str| {
        analyze_clean_parse(source)
            .diagnostics
            .iter()
            .filter(|diagnostic| matches!(diagnostic.kind, DiagnosticKind::UnreachableCode))
            .count()
    };
    // A loop that only returns needs no return after it, and code after it
    // is unreachable; an inner loop's unlabelled `break` does not change that.
    let returns_only = unreachable_after(
        r"
            main :: proc() i32 {
                while true {
                    for 0..<3 |_| { break }
                    return 1
                }
                return 2
            }
        ",
    );
    assert_eq!(returns_only, 1);
    // A labelled `break` in a nested loop leaves the outer loop.
    let labelled = analyze_clean_parse(
        r"
            main :: proc() i32 {
                while :outer true {
                    for 0..<3 |_| { break :outer }
                }
                return 2
            }
        ",
    );
    assert!(
        labelled.diagnostics.is_empty(),
        "{:?}",
        labelled.diagnostics
    );
}

/// Analyzes source that must parse without errors, so a test cannot pass on
/// a module the parser only partly understood.
fn analyze_clean_parse(source: &str) -> AnalysisResult {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    analyze(&parsed.module)
}

#[test]
fn invalid_block_value_diagnostics_are_structured() {
    let give_source = r"
            MyError :: error {
                not_found,
            }

            parse :: proc() MyError!i32 {
                return MyError.not_found
            }

            main :: proc() i32 {
                value := parse() catch |err| {
                    give false
                }
                return value
            }
        ";
    let give_analyzed = analyze(&parse(give_source).module);
    assert!(
        give_analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::GiveTypeMismatch { expected, actual, .. }
                if expected == "i32" && actual == "bool" && diagnostic.span.is_some()
        )),
        "{:?}",
        give_analyzed.diagnostics
    );

    let unhandled_source = r"
            MyError :: error {
                not_found,
            }

            parse :: proc() MyError!i32 {
                return MyError.not_found
            }

            main :: proc() void {
                parse()
            }
        ";
    let unhandled_analyzed = analyze(&parse(unhandled_source).module);
    assert!(
        unhandled_analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::UnhandledErrorUnionExpression { ty }
                    if ty == "MyError!i32" && diagnostic.span.is_some()
            )),
        "{:?}",
        unhandled_analyzed.diagnostics
    );
}
