use crate::{ExprSyntax, ItemSyntax, StmtSyntax, StructMemberSyntax, parse};

#[test]
fn nested_calls_do_not_speculatively_parse_their_arguments_twice() {
    let depth = 30;
    let source = format!(
        "main :: proc() {{ return {}0{} }}",
        "f(".repeat(depth),
        ")".repeat(depth)
    );
    let parsed = parse(&source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
}

#[test]
fn excessive_nesting_reports_a_location_instead_of_overflowing_the_stack() {
    let sources = [
        format!(
            "main :: proc() {{ return {}0{} }}",
            "f(".repeat(500),
            ")".repeat(500)
        ),
        format!("main :: proc(value: {}i32) {{}}", "?".repeat(500)),
        format!(
            "main :: proc() {{ {} {} }}",
            "defer {".repeat(500),
            "}".repeat(500)
        ),
    ];
    for source in sources {
        let parsed = parse(&source);
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("nesting limit")
                    && diagnostic.span.is_some()),
            "{:?}",
            parsed.diagnostics
        );
    }
}

#[test]
fn failed_headers_keep_their_bodies_out_of_the_enclosing_scope() {
    let parsed =
        parse("main :: proc() {\nwhile + {\ninside :: 1\n}\nafter :: 2\n}\npub next :: 3\n");
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    let ItemSyntax::Proc(main) = &parsed.module.items[0] else {
        panic!("expected main");
    };
    let [StmtSyntax::While(header), StmtSyntax::Binding(after)] = main.body.statements.as_slice()
    else {
        panic!("expected the while and `after`: {:?}", main.body);
    };
    assert!(matches!(header.condition, ExprSyntax::Invalid(_)));
    assert!(
        matches!(header.body.statements.as_slice(), [StmtSyntax::Binding(inside)] if inside.name == "inside")
    );
    assert_eq!(after.name, "after");
    assert!(matches!(&parsed.module.items[1], ItemSyntax::Public { .. }));

    let parsed = parse("broken :: + {\ninside :: 1\n}\npub next :: 3\n");
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    let [ItemSyntax::Const(broken), ItemSyntax::Public { .. }] = parsed.module.items.as_slice()
    else {
        panic!("expected `broken` and `next`: {:?}", parsed.module.items);
    };
    assert!(matches!(broken.value, ExprSyntax::Invalid(_)));
}

#[test]
fn member_recovery_keeps_later_members_without_inventing_declarations() {
    let parsed = parse("Box :: struct {\nbroken :: +\npub next :: union { value: i32, }\n}\n");
    assert!(!parsed.diagnostics.is_empty());
    let ItemSyntax::Struct(item) = &parsed.module.items[0] else {
        panic!("expected struct");
    };
    assert_eq!(item.members.len(), 2);
    assert!(
        matches!(&item.members[0], StructMemberSyntax::Item(ItemSyntax::Const(broken)) if matches!(broken.value, ExprSyntax::Invalid(_)))
    );
    assert!(
        matches!(&item.members[1], StructMemberSyntax::Item(ItemSyntax::Public { item, .. }) if matches!(item.as_ref(), ItemSyntax::Union(_)))
    );
}

#[test]
fn anonymous_struct_members_use_the_same_declaration_grammar() {
    let parsed = parse(
        "Make :: comptime proc() type { return struct { pub Value :: union { integer: i32, } } }",
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Proc(proc) = &parsed.module.items[0] else {
        panic!("expected proc");
    };
    let StmtSyntax::Return {
        value: Some(ExprSyntax::StructType(members, _)),
        ..
    } = &proc.body.statements[0]
    else {
        panic!("expected anonymous struct");
    };
    assert!(
        matches!(&members[0], StructMemberSyntax::Item(ItemSyntax::Public { item, .. }) if matches!(item.as_ref(), ItemSyntax::Union(_)))
    );
}

#[test]
fn ineffective_field_mutability_is_rejected_at_the_keyword() {
    for source in [
        "Box :: struct { value: mut i32, }",
        "Make :: comptime proc() type { return struct { value: mut i32, } }",
    ] {
        let parsed = parse(source);
        let diagnostic = parsed
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains("fields are always mutable"));
        assert!(diagnostic.is_some(), "{:?}", parsed.diagnostics);
        assert_eq!(
            diagnostic
                .and_then(|diagnostic| diagnostic.span)
                .map(|span| &source[span.start..span.end]),
            Some("mut")
        );
    }
}

#[test]
fn orelse_in_a_header_does_not_consume_the_body_as_a_tag_payload() {
    let parsed = parse("main :: proc() { while optional orelse state.ready { return } }");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
}

#[test]
fn offset_of_accepts_structural_type_arguments() {
    let parsed = parse("offset :: @offsetOf([3]i32, \"field\")");
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Const(item) = &parsed.module.items[0] else {
        panic!("expected const");
    };
    assert!(
        matches!(&item.value, ExprSyntax::Call(_, args, _) if matches!(&args[0], ExprSyntax::Type(_)))
    );
}

#[test]
fn unterminated_strings_end_at_the_line_and_keep_the_next_declaration() {
    let parsed = parse("broken :: \"unterminated\nnext :: 1\n");
    assert_eq!(parsed.diagnostics.len(), 1, "{:?}", parsed.diagnostics);
    assert!(
        parsed.diagnostics[0]
            .message
            .contains("unterminated string")
    );
    let [ItemSyntax::Const(broken), ItemSyntax::Const(next)] = parsed.module.items.as_slice()
    else {
        panic!("expected `broken` and `next`: {:?}", parsed.module.items);
    };
    assert!(matches!(broken.value, ExprSyntax::Invalid(_)));
    assert_eq!(next.name, "next");
}
