use super::helpers::*;
use crate::*;

#[test]
fn analyzes_tag_constructors_and_match_bindings() {
    let source = r"
            MyTag :: tag {
                num : i32,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .flag |_| => {
                        return 0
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
    let Decl::Struct(tag) = &analyzed.module.decls[0] else {
        panic!("expected tag decl");
    };
    assert!(matches!(tag.kind, AggregateKind::Tag));

    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        value.kind,
        ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            ..
        } if tag_name == "MyTag" && variant_name == "num"
    ));
    let Stmt::Match { arms, .. } = &main.body.statements[1] else {
        panic!("expected match");
    };
    let MatchPattern::TagVariant {
        name,
        payload: Some(payload),
        ..
    } = &arms[0].pattern
    else {
        panic!("expected payload tag pattern");
    };
    let MatchPattern::Binding(binding) = payload.as_ref() else {
        panic!("expected tag payload binding");
    };
    assert_eq!(name, "num");
    assert_eq!(binding.ty, Type::I32);
}
#[test]
fn duplicate_match_arm_diagnostics_are_structured() {
    let bool_source = r"
            main :: proc() i32 {
                value :: true
                match value {
                    true => {
                        return 1
                    }
                    true => {
                        return 2
                    }
                }
                return 0
            }
        ";

    let bool_analyzed = analyze(&parse(bool_source).module);
    assert!(
        bool_analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::DuplicateMatchArm { pattern } if pattern == "true"
        )),
        "{:?}",
        bool_analyzed.diagnostics
    );

    let tag_source = r"
            MyTag :: tag {
                num : i32,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .num |item| => {
                        return item
                    }
                }
                return 0
            }
        ";

    let tag_analyzed = analyze(&parse(tag_source).module);
    assert!(
        tag_analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::DuplicateMatchArm { pattern } if pattern == ".num"
        )),
        "{:?}",
        tag_analyzed.diagnostics
    );
}
#[test]
fn match_arms_after_wildcard_are_unreachable() {
    let source = r"
            main :: proc() i32 {
                match true {
                    _ => { return 1 }
                    false => { return 2 }
                }
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnreachableMatchArm { reason }
                if reason.contains("previous `_` arm") && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn duplicate_literal_match_arms_are_diagnosed() {
    let source = r#"
            main :: proc() i32 {
                value :: "same"
                match value {
                    "same" => { return 1 }
                    "same" => { return 2 }
                    _ => { return 3 }
                }
            }
        "#;

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::DuplicateMatchArm { pattern } if pattern == "\"same\""
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn empty_integer_match_ranges_are_located_errors() {
    let source = r"
            main :: proc(value: i32) i32 {
                match value {
                    4..<4 => { return 1 }
                    _ => { return 0 }
                }
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidMatchRange { range }
                if range == "4..<4" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn values_covered_by_previous_match_ranges_are_unreachable() {
    let source = r"
            main :: proc(value: i32) i32 {
                match value {
                    1..=5 => { return 1 }
                    3 => { return 2 }
                    _ => { return 0 }
                }
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnreachableMatchArm { reason }
                if reason.contains("range") && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn analyzes_recursive_patterns_and_guard_bindings() {
    let source = r"
        Payload :: struct { code: i32 }
        Message :: tag { payload: Payload }

        main :: proc(value: ?Message) i32 {
            match value {
                Some(.payload |{ code: code }|) if code == 7 => {
                    return code
                }
                Some(_) => {
                    return 1
                }
                None => {
                    return 0
                }
            }
        }
    ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn match_guards_are_boolean_and_do_not_contribute_to_coverage() {
    let source = r"
        main :: proc(value: bool) i32 {
            match value {
                _ if 1 => { return 1 }
                _ if value => { return 2 }
            }
            return 0
        }
    ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::MatchGuardTypeMismatch { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(diagnostic.kind, DiagnosticKind::NonExhaustiveMatch)),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        !analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::UnreachableMatchArm { .. }
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn duplicate_recursive_pattern_bindings_are_located_errors() {
    let source = r"
        Pair :: struct { left: i32, right: i32 }
        main :: proc(value: Pair) i32 {
            match value {
                { left: item, right: item } => { return item }
            }
        }
    ";

    let analyzed = analyze(&parse(source).module);
    assert!(analyzed.diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::DuplicatePatternBinding { name }
            if name == "item" && diagnostic.span.is_some()
    )));
}
#[test]
fn invalid_match_pattern_diagnostics_are_structured() {
    let tag_source = r"
            MyTag :: tag {
                num : i32,
                empty : void,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .missing => {
                        return 1
                    }
                    .num => {
                        return 2
                    }
                    .empty |item| => {
                        return 3
                    }
                }
                return 0
            }
        ";

    let tag_analyzed = analyze(&parse(tag_source).module);
    assert!(
        tag_analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownTagVariant { tag, variant }
                if tag == "MyTag" && variant == "missing" && diagnostic.span.is_some()
        )),
        "{:?}",
        tag_analyzed.diagnostics
    );
    assert!(
        tag_analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TagVariantPatternMissingCapture { tag, variant }
                if tag == "MyTag" && variant == "num" && diagnostic.span.is_some()
        )),
        "{:?}",
        tag_analyzed.diagnostics
    );
    assert!(
        tag_analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TagVariantPatternUnexpectedCapture { tag, variant }
                if tag == "MyTag" && variant == "empty" && diagnostic.span.is_some()
        )),
        "{:?}",
        tag_analyzed.diagnostics
    );
}
#[test]
fn invalid_literal_match_pattern_diagnostics_are_structured() {
    let literal_source = r#"
            main :: proc() i32 {
                value :: 1
                match value {
                    true => {
                        return 1
                    }
                    "item" => {
                        return 2
                    }
                    None => {
                        return 3
                    }
                }
                return 0
            }
        "#;

    let literal_analyzed = analyze(&parse(literal_source).module);
    assert!(
        literal_analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::BoolPatternMismatch { actual }
                    if actual == "untyped int" && diagnostic.span.is_some()
            )),
        "{:?}",
        literal_analyzed.diagnostics
    );
    assert!(
        literal_analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::StringPatternMismatch { actual }
                    if actual == "untyped int" && diagnostic.span.is_some()
            )),
        "{:?}",
        literal_analyzed.diagnostics
    );
    assert!(
        literal_analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::OptionNonePatternMismatch { actual }
                    if actual == "untyped int" && diagnostic.span.is_some()
            )),
        "{:?}",
        literal_analyzed.diagnostics
    );
}
#[test]
fn invalid_tag_constructor_diagnostics_are_structured() {
    let source = r"
            MyTag :: tag {
                empty : void,
                num : i32,
            }

            main :: proc() i32 {
                value :: 1
                invalid_shape :: value.foo{1}
                unknown_variant :: MyTag.missing{1}
                unexpected_payload :: MyTag.empty{1}
                wrong_payload :: MyTag.num{true}
                missing_payload :: MyTag.num{}
                return 0
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| matches!(&diagnostic.kind, DiagnosticKind::InvalidTagConstruction)),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownTagVariant { tag, variant }
                if tag == "MyTag" && variant == "missing"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TagVariantUnexpectedPayload { tag, variant }
                if tag == "MyTag" && variant == "empty"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TagVariantPayloadTypeMismatch {
                tag,
                variant,
                expected,
                actual
            } if tag == "MyTag" && variant == "num" && expected == "i32" && actual == "bool"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TagVariantMissingPayload {
                tag,
                variant,
                expected
            } if tag == "MyTag" && variant == "num" && expected == "i32"
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn analyzes_empty_tag_variant_construction_and_pattern() {
    let source = r"
            MyTag :: tag {
                empty : void,
                int : i32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.empty{}
                match value {
                    .empty => {
                        return 0
                    }
                    .int |item| => {
                        return item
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
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        value.kind,
        ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            value: None,
        } if tag_name == "MyTag" && variant_name == "empty"
    ));
    let Stmt::Match { arms, .. } = &main.body.statements[1] else {
        panic!("expected match");
    };
    assert!(matches!(
        arms[0].pattern,
        MatchPattern::TagVariant {
            ref name,
            payload: None,
            ..
        } if name == "empty"
    ));
}
