use super::helpers::*;
use crate::*;

#[test]
fn analyzes_option_types_and_some_match_bindings() {
    let source = r"
            Node :: struct {
                value : i32,
                next : ?^Node,
            }

            main :: proc() i32 {
                tail : Node = Node.{
                    value: 32,
                    next: None,
                }
                head : Node = Node.{
                    value: 10,
                    next: Some(^tail),
                }
                match head.next {
                    Some(node) => {
                        return head.value + node^.value
                    }
                    None => {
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

    let Decl::Struct(node) = &analyzed.module.decls[0] else {
        panic!("expected struct");
    };
    assert!(matches!(
        node.fields[1].ty,
        Type::Option(ref inner)
            if matches!(inner.as_ref(), Type::Pointer { pointee, mutable: false, .. } if matches!(pointee.as_ref(), Type::Aggregate(aggregate) if aggregate.name.as_ref() == "Node"))
    ));

    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Match { value, arms, .. } = &main.body.statements[2] else {
        panic!("expected match");
    };
    assert!(matches!(value.ty, Type::Option(_)));
    let MatchPattern::OptionSome { payload, .. } = &arms[0].pattern else {
        panic!("expected Some pattern");
    };
    let MatchPattern::Binding(binding) = payload.as_ref() else {
        panic!("expected option payload binding");
    };
    assert!(
        matches!(&binding.ty, Type::Pointer { pointee, mutable: false, .. } if matches!(pointee.as_ref(), Type::Aggregate(aggregate) if aggregate.name.as_ref() == "Node"))
    );
    let Stmt::Return {
        value: Some(return_value),
        ..
    } = &arms[0].block.statements[0]
    else {
        panic!("expected return");
    };
    assert_eq!(return_value.ty, Type::I32);
}
#[test]
fn rejects_dereferencing_nullable_pointers_without_match() {
    let source = r"
            Node :: struct {
                value : i32,
                next : ?^Node,
            }

            main :: proc() i32 {
                node : Node = Node.{
                    value: 10,
                    next: None,
                }
                return node.next^.value
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| matches!(
            diag.kind,
            DiagnosticKind::NullableDereference {
                nullable_pointer: true,
            } if diag.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_field_access_on_nullable_values_without_match() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                maybe : ?Pair = None
                return maybe.left
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| matches!(
            &diag.kind,
            DiagnosticKind::NullableFieldAccess { nullable, field }
                if nullable == "?Pair" && field == "left" && diag.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_binding_nullable_value_as_nonnullable_without_match() {
    let source = r"
            main :: proc() i32 {
                maybe : ?i32 = None
                value : i32 = maybe
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains(
                "Expected `i32`. Found nullable `?i32` instead. Handle `?T` with `match` first."
            )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_assigning_nullable_value_to_nonnullable_without_match() {
    let source = r"
            main :: proc() i32 {
                value : i32 = 0
                maybe : ?i32 = None
                value = maybe
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains(
                "Expected `i32`. Found nullable `?i32` instead. Handle `?T` with `match` first."
            )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_returning_nullable_value_as_nonnullable_without_match() {
    let source = r"
            main :: proc() i32 {
                maybe : ?i32 = None
                return maybe
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains(
                "Expected `i32`. Found nullable `?i32` instead. Handle `?T` with `match` first."
            )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn rejects_passing_nullable_argument_to_nonnullable_param_without_match() {
    let source = r"
            use_value :: proc(value: i32) i32 {
                return value
            }

            main :: proc() i32 {
                maybe : ?i32 = None
                return use_value(maybe)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains(
                "Expected `i32`. Found nullable `?i32` instead. Handle `?T` with `match` first."
            )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn diagnoses_nullable_argument_use_with_match_guidance() {
    let source = r"
            takes :: proc(value: i32) void {}

            main :: proc() void {
                maybe : ?i32 = None
                takes(maybe)
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| { diag.message.contains("Handle `?T` with `match` first") })
    );
}
