use super::helpers::*;
use crate::*;

#[test]
fn rejects_compile_time_only_expression_statements_in_runtime_procs() {
    let source = r#"
            main :: proc() i32 {
                std :: @import("std")
                std
                return 0
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
                DiagnosticKind::RuntimeOnlyValueUse { context, actual }
                if context == "expression statements must be runtime-lowerable"
                    && actual == "module"
                    && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn type_mismatch_guidance_diagnostics_are_structured() {
    let source = r"
            MyError :: error {
                bad,
            }

            parse :: proc() MyError!i32 {
                return MyError.bad
            }

            takes :: proc(value: i32) void {}

            binding_nullable :: proc() void {
                maybe : ?i32 = None
                value : i32 = maybe
            }

            assignment_error_union :: proc() void {
                value : i32 = 0
                value = parse()
            }

            returning_nullable :: proc() i32 {
                maybe : ?i32 = None
                return maybe
            }

            orelse_nullable_fallback :: proc() i32 {
                maybe : ?i32 = None
                fallback : ?i32 = None
                value := maybe orelse fallback
                return value
            }

            call_error_union :: proc() void {
                takes(parse())
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BindingTypeMismatch {
                binding,
                expected,
                actual,
                guidance: Some(TypeMismatchGuidance::MatchNullable),
            } if binding == "value" && expected == "i32" && actual == "?i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AssignmentTypeMismatch {
                expected,
                actual,
                guidance: Some(TypeMismatchGuidance::HandleErrorUnion),
            } if expected == "i32" && actual == "MyError!i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ReturnTypeMismatch {
                expected,
                actual,
                guidance: Some(TypeMismatchGuidance::MatchNullable),
            } if expected == "i32" && actual == "?i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OrElseFallbackTypeMismatch {
                expected,
                actual,
                guidance: Some(TypeMismatchGuidance::MatchNullable),
            } if expected == "i32" && actual == "?i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::CallArgumentTypeMismatch {
                parameter,
                expected,
                actual,
                guidance: Some(TypeMismatchGuidance::HandleErrorUnion),
            } if parameter == "value" && expected == "i32" && actual == "MyError!i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_for_range_diagnostics_are_structured() {
    let source = r"
            main :: proc(text: string, flag: bool, limit: u64) i32 {
                for flag..<text |item| {
                }
                for true..<false |item| {
                }
                for -1..<limit |item| {
                }
                return 0
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ForRangeBoundsIncompatible { start, end }
                if start == "bool" && end == "string" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ForRangeRequiresIntegerBounds { actual }
                if actual == "bool" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ForRangeBoundsIncompatibleWithType { start, end, range }
                if start == "untyped int" && end == "u64" && range == "u64" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_address_of_non_place_expressions() {
    let source = r"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                ptr :: ^add_one(1)
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::AddressOfNonPlace if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_expression_diagnostics_are_structured() {
    let source = r"
            MyTag :: tag {
                value : i32,
            }

            main :: proc() void {
                _tag := MyTag.{
                    value: 1,
                }
                _neg := -false
                _not := not 1
                _array : [2]i32 : [1, false]
                _member := .missing
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::TagStructLiteralConstruction if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidUnaryNegation if diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::LogicalNotRequiresBool { actual }
                if actual == "untyped int" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ArrayElementTypeMismatch { expected, actual }
                if expected == "untyped int" && actual == "bool" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownInferredMember { member }
                if member == "missing" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn slice_index_expressions_use_element_type() {
    let source = r"
            main :: proc(items: []i32) i32 {
                value :: items[0]
                return value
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
    let Stmt::Bind { value, binding, .. } = &main.body.statements[0] else {
        panic!("expected value binding");
    };
    assert_eq!(binding.ty, Type::I32);
    assert_eq!(value.ty, Type::I32);
    assert!(matches!(value.kind, ExprKind::SliceIndex(_, _)));
}
#[test]
fn slice_index_assignment_targets_use_element_type() {
    let source = r"
            main :: proc(items: []mut i32) void {
                items[0] = 7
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
    let Stmt::Assign { target, value, .. } = &main.body.statements[0] else {
        panic!("expected assignment");
    };
    assert_eq!(target.ty, Type::I32);
    assert_eq!(value.ty, Type::I32);
    assert!(matches!(
        target.projections.as_slice(),
        [PlaceProjection::Index(index)] if index.ty == Type::ConstInt
    ));
}
#[test]
fn unknown_length_array_index_expressions_use_element_type() {
    let source = r"
            main :: proc(items: [*]i32) i32 {
                value :: items[0]
                return value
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
    let Stmt::Bind { value, binding, .. } = &main.body.statements[0] else {
        panic!("expected value binding");
    };
    assert_eq!(binding.ty, Type::I32);
    assert_eq!(value.ty, Type::I32);
    assert!(matches!(value.kind, ExprKind::SliceIndex(_, _)));
}
#[test]
fn unknown_length_array_fields_are_not_available() {
    let source = r"
            main :: proc(items: [*]i32) u64 {
                return items.len
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("`[*]T` is not a pointer and only supports indexing")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn ptr_cast_converts_slice_to_unknown_length_array() {
    let source = r"
            use_items :: proc(items: [*]mut i32) i32 {
                items[0] = 7
                return items[0]
            }

            main :: proc() i32 {
                items_storage : mut [4]i32 = @splat([4]i32, 0)
                items :: @sliceFromPtr(@ptrCast([*]mut i32, ^items_storage[0]), 4)
                return use_items(@ptrCast([*]mut i32, items))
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
fn rejects_implicit_slice_to_unknown_length_array() {
    let source = r"
            use_items :: proc(items: [*]mut i32) i32 {
                return items[0]
            }

            main :: proc() i32 {
                items_storage : mut [4]i32 = @splat([4]i32, 0)
                items :: @sliceFromPtr(@ptrCast([*]mut i32, ^items_storage[0]), 4)
                return use_items(items)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("expects `[*]mut i32` but got `[]mut i32`")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn mutable_unknown_length_array_views_allow_index_assignment() {
    let source = r"
            main :: proc(items: [*]mut i32) i32 {
                items[0] = 7
                return items[0]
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
fn readonly_unknown_length_array_views_reject_index_assignment() {
    let source = r"
            main :: proc(items: [*]i32) i32 {
                items[0] = 7
                return items[0]
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("use a `mut` pointer, slice, or unknown-length array view")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn readonly_unknown_length_array_view_diagnostic_mentions_mut_view() {
    let source = r"
            main :: proc(items: mut [*]i32) i32 {
                items[0] = 7
                return items[0]
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("use a `mut` pointer, slice, or unknown-length array view")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn fixed_array_literals_and_indexes_use_element_type() {
    let source = r"
            main :: proc() i32 {
                items : [3]i32 : [1, 2, 3]
                value :: items[1]
                return value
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
    let Stmt::Bind { binding, .. } = &main.body.statements[0] else {
        panic!("expected array binding");
    };
    assert!(matches!(
        binding.ty,
        Type::FixedArray {
            len: 3,
            ref element,
        } if matches!(element.as_ref(), Type::I32)
    ));
    let Stmt::Bind { value, binding, .. } = &main.body.statements[1] else {
        panic!("expected indexed binding");
    };
    assert_eq!(binding.ty, Type::I32);
    assert_eq!(value.ty, Type::I32);
    assert!(matches!(value.kind, ExprKind::SliceIndex(_, _)));
}
#[test]
fn invalid_index_diagnostics_are_structured() {
    let source = r"
            main :: proc() i32 {
                items : [3]i32 : [1, 2, 3]
                bad_index :: items[true]
                bad_float_index :: items[1.0]
                bad_start :: items[false..2]
                bad_end :: items[0..true]
                value : mut i32 = 1
                bad_range_target :: value[0..1]
                value[0] = 2
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    for invalid_type in ["bool", "untyped float"] {
        assert!(
            analyzed.diagnostics.iter().any(|diagnostic| matches!(
                &diagnostic.kind,
                DiagnosticKind::InvalidIndexType { actual }
                    if actual == invalid_type && diagnostic.span.is_some()
            )),
            "{:?}",
            analyzed.diagnostics
        );
    }
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidSliceRangeBound {
                bound: SliceRangeBound::Start,
                actual
            } if actual == "bool"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidSliceRangeBound {
                bound: SliceRangeBound::End,
                actual
            } if actual == "bool"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::NonSliceRangeTarget { actual } if actual == "i32"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::NonIndexableType {
                actual,
                assignment_target: true
            } if actual == "i32"
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn mutable_fixed_array_bindings_allow_index_assignment() {
    let source = r"
            main :: proc() i32 {
                items : mut [3]i32 = [1, 2, 3]
                items[1] = 7
                return items[1]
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
fn readonly_fixed_array_bindings_reject_index_assignment() {
    let source = r"
            main :: proc() i32 {
                items : [3]i32 : [1, 2, 3]
                items[1] = 7
                return items[1]
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("use `items : mut Type = value`")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn can_take_address_of_slice_index_places() {
    let source = r"
            main :: proc(items: []i32) ^mut i32 {
                return ^items[0]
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
    let Stmt::Return {
        value: Some(value), ..
    } = &main.body.statements[0]
    else {
        panic!("expected return");
    };
    assert!(matches!(
        value.kind,
        ExprKind::AddressOf(ref inner) if matches!(inner.kind, ExprKind::SliceIndex(_, _))
    ));
    assert!(matches!(value.ty, Type::Pointer { mutable: true, .. }));
}
#[test]
fn mutable_slice_views_allow_index_assignment() {
    let source = r"
            main :: proc(items: []mut i32) i32 {
                items[0] = 7
                return items[0]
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
fn readonly_slice_views_reject_index_assignment() {
    let source = r"
            main :: proc(items: []i32) i32 {
                items[0] = 7
                return items[0]
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("use a `mut` pointer, slice, or unknown-length array view")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn array_splat_rejects_invalid_arguments_at_their_source() {
    for expression in [
        "@splat([2]u8)",
        "@splat(u8, 0)",
        "@splat([2]u8, false)",
        "@splat([2]u8, 256)",
    ] {
        let source = format!("main :: proc() {{ _ = {expression} }}");
        let parsed = parse(&source);
        assert!(
            parsed.diagnostics.is_empty(),
            "{expression}: {:?}",
            parsed.diagnostics
        );
        let analyzed = analyze(&parsed.module);
        assert!(
            analyzed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.span.is_some()),
            "{expression}: {:?}",
            analyzed.diagnostics
        );
    }
}
