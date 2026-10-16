use super::{ItemSyntax, StructMemberSyntax, parse};

mod shadowing;

#[test]
fn parses_name_first_items_and_bindings() {
    let source = r"
            ; a comment
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
                point : Vec2 = input
                value :: 1
                typed : i64 = value
                counter := 1
                counter = 2
                self_ty :: @This()
                point.x = value
                return value
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert_eq!(result.module.items.len(), 2);
    match &result.module.items[0] {
        ItemSyntax::Struct(item) => {
            assert_eq!(item.note, Some(vec!["a comment".to_string()].into()));
            assert_eq!(item.members.len(), 2);
        }
        _ => panic!("expected struct"),
    }
    match &result.module.items[1] {
        ItemSyntax::Proc(proc) => {
            assert!(proc.params[0].mutable);
            assert!(proc.params_trailing_comma);
            assert_eq!(proc.note, None);
            match &proc.body.statements[0] {
                super::StmtSyntax::Binding(binding) => {
                    assert_eq!(binding.note, None);
                    assert!(binding.reassignable);
                    assert!(!binding.mutable);
                }
                _ => panic!("expected binding"),
            }
            match &proc.body.statements[3] {
                super::StmtSyntax::Binding(binding) => {
                    assert!(binding.reassignable);
                    assert!(!binding.mutable);
                }
                _ => panic!("expected typed reassignable binding"),
            }
        }
        _ => panic!("expected proc"),
    }
}

#[test]
fn parses_public_opaque_handle_with_note() {
    let result = parse("; native handle\npub Handle :: opaque\n");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Public { item, .. } = &result.module.items[0] else {
        panic!("expected public declaration");
    };
    let ItemSyntax::Opaque(item) = item.as_ref() else {
        panic!("expected opaque declaration");
    };
    assert_eq!(item.name, "Handle");
    assert_eq!(item.note, Some(vec!["native handle".to_string()].into()));
}

#[test]
fn rejects_dot_dot_in_proc_parameters_at_its_source_span() {
    for source in [
        r#"printf :: @extern(.c, "printf", proc(format: ^u8, ..) i32)"#,
        "bad :: proc(first: i32, ..) i32 { return first }",
    ] {
        let result = parse(source);
        let Some(dot_dot) = source.find("..") else {
            panic!("test source contains `..`");
        };
        assert!(result.diagnostics.iter().any(|diagnostic| {
            diagnostic.message.contains("expected parameter name")
                && diagnostic.span == Some(ysa_diagnostics::Span::new(dot_dot, dot_dot + 2))
        }));
    }
}

#[test]
fn parses_builtin_type_in_proc_return_and_struct_literal() {
    let result = parse(
        r"
            Box :: struct {
                init :: proc() @This() {
                    return @This().{}
                }
            }
        ",
    );

    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Struct(item) = &result.module.items[0] else {
        panic!("expected struct");
    };
    let StructMemberSyntax::Item(ItemSyntax::Proc(proc)) = &item.members[0] else {
        panic!("expected procedure member");
    };
    assert!(matches!(
        proc.return_type,
        Some(super::TypeSyntax::BuiltinCall { .. })
    ));
    assert!(matches!(
        proc.body.statements[0],
        super::StmtSyntax::Return {
            value: Some(super::ExprSyntax::StructValue(
                super::TypeSyntax::BuiltinCall { .. },
                _,
                _
            )),
            ..
        }
    ));
}

#[test]
fn rejects_underscore_bindings_in_favor_of_explicit_discard() {
    let parsed = super::parse(
        r"
            main :: proc() {
                _ := compute()
            }
        ",
    );
    assert!(parsed.diagnostics.iter().any(|diagnostic| {
        diagnostic.message.contains("write `_ = expression`") && diagnostic.span.is_some()
    }));
}

#[test]
fn parses_mutable_typed_binding_separately_from_reassignable_binding() {
    let source = r"
            main :: proc() {
                owned : mut Vec2 = input
                reassignable : Vec2 = input
                readonly : Vec2 : input
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let bindings = proc
        .body
        .statements
        .iter()
        .map(|statement| match statement {
            super::StmtSyntax::Binding(binding) => binding,
            _ => panic!("expected binding"),
        })
        .collect::<Vec<_>>();

    assert!(bindings[0].reassignable);
    assert!(bindings[0].mutable);
    assert!(bindings[1].reassignable);
    assert!(!bindings[1].mutable);
    assert!(!bindings[2].reassignable);
    assert!(!bindings[2].mutable);
}

#[test]
fn attaches_leading_comment_blocks_to_bindings() {
    let source = r"
            main :: proc () {
                ; first
                ; second
                value :: 1
            }
        ";

    let result = parse(source);
    match &result.module.items[0] {
        ItemSyntax::Proc(proc) => match &proc.body.statements[0] {
            super::StmtSyntax::Binding(binding) => {
                assert_eq!(
                    binding.note,
                    Some(vec!["first".to_string(), "second".to_string()].into())
                );
            }
            _ => panic!("expected binding"),
        },
        _ => panic!("expected proc"),
    }
}

#[test]
fn parses_nested_struct_members() {
    let source = r"
            Vec2 :: struct {
                x : i64,
                zero :: proc() Vec2 {
                    return value
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    match &result.module.items[0] {
        ItemSyntax::Struct(item) => {
            assert!(matches!(item.members[0], StructMemberSyntax::Field(_)));
            assert!(matches!(
                item.members[1],
                StructMemberSyntax::Item(ItemSyntax::Proc(_))
            ));
        }
        _ => panic!("expected struct"),
    }
}

#[test]
fn parses_nested_tag_members() {
    let source = r"
            Node :: struct {
                Kind :: tag {
                    leaf : void,
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    match &result.module.items[0] {
        ItemSyntax::Struct(item) => {
            assert!(matches!(
                item.members[0],
                StructMemberSyntax::Item(ItemSyntax::Tag(_))
            ));
        }
        _ => panic!("expected struct"),
    }
}

#[test]
fn parses_const_items_and_nested_const_members() {
    let source = r"
            Name :: @This()

            Bar :: struct {
                Foo :: 42
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(matches!(result.module.items[0], ItemSyntax::Const(_)));
    match &result.module.items[1] {
        ItemSyntax::Struct(item) => {
            assert!(matches!(
                item.members[0],
                StructMemberSyntax::Item(ItemSyntax::Const(_))
            ));
        }
        _ => panic!("expected struct"),
    }
}

#[test]
fn parses_import_calls_and_string_literals() {
    let source = r#"
            main :: proc() {
                std :: @import("std")
                debug :: std.debug
            }
        "#;

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    match &result.module.items[0] {
        ItemSyntax::Proc(proc) => match &proc.body.statements[0] {
            super::StmtSyntax::Binding(binding) => match &binding.value {
                super::ExprSyntax::Call(callee, args, _) => {
                    assert!(matches!(callee.as_ref(), super::ExprSyntax::Builtin(_)));
                    assert!(matches!(args[0], super::ExprSyntax::String(_, _)));
                }
                _ => panic!("expected call"),
            },
            _ => panic!("expected binding"),
        },
        _ => panic!("expected proc"),
    }
}

#[test]
fn parses_escaped_string_literals() {
    let result = parse(r#"main :: proc() { value :: "line\n\"quoted\"" }"#);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(binding) = &proc.body.statements[0] else {
        panic!("expected binding");
    };
    let super::ExprSyntax::String(value, _) = &binding.value else {
        panic!("expected string literal");
    };
    assert_eq!(value, "line\n\"quoted\"");
}

#[test]
fn parser_reports_invalid_string_escapes() {
    let result = parse(r#"main :: proc() { value :: "bad\q" }"#);

    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == "invalid string escape `\\q`"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn lexer_reports_invalid_characters_instead_of_skipping_them() {
    let result = parse("main :: proc() { value :: 1 # 2 }");

    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == "invalid character `#`"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn lexer_reports_invalid_integer_literals_instead_of_defaulting_them() {
    let result = parse("main :: proc() { value :: 999999999999999999999999999999999999999 }");

    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("invalid integer literal")),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn lexer_reports_unterminated_strings_instead_of_accepting_them() {
    let result = parse("main :: proc() { value :: \"unterminated }");

    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message == "unterminated string literal"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn parses_slice_and_pointer_types() {
    let source = r#"
            Buf :: struct {
                bytes : []u8,
                inline : [4]u8,
                head : ^i32,
            }

            main :: proc(
                input: []i64,
                unknown: [*]mut u8,
                inline: [3]i32,
                ptr: ^f32,
            ) string {
                view : []u8 : input
                values : [3]i32 : [1, 2, 3]
                return "ok"
            }
        "#;

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[test]
fn parses_negative_integer_literals() {
    let source = r"
            main :: proc() i32 {
                value : i32 : -12
                return value
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[test]
fn parses_binary_operators_with_precedence() {
    let source = r"
            main :: proc() i32 {
                value : i32 : 1 + 2 * 3
                same : bool : value == 7
                mask : i32 : value bAnd 7
                wrap : i32 : value +% 1
                return value
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[test]
fn parses_type_calls_and_anonymous_struct_type_exprs() {
    let source = r"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    items: []T,
                    len: u64,
                }
            }

            main :: proc(list: ArrayList(i32)) u64 {
                return list.len
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(type_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    assert!(type_proc.comptime);
    assert!(matches!(
        type_proc.params[0].ty,
        super::TypeSyntax::Named { ref name, .. } if name == "type"
            || matches!(type_proc.params[0].ty, super::TypeSyntax::Builtin { kind: super::BuiltinTypeSyntax::Type, .. })
    ));
    assert!(matches!(
        type_proc.return_type,
        Some(super::TypeSyntax::Named { ref name, .. }) if name == "type"
            || matches!(type_proc.return_type, Some(super::TypeSyntax::Builtin { kind: super::BuiltinTypeSyntax::Type, .. }))
    ));
    let super::StmtSyntax::Return {
        value: Some(super::ExprSyntax::StructType(members, _)),
        ..
    } = &type_proc.body.statements[0]
    else {
        panic!("expected anonymous struct return");
    };
    assert_eq!(members.len(), 2);

    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    assert!(matches!(
        main_proc.params[0].ty,
        super::TypeSyntax::Call { ref callee, ref args, .. }
            if callee.len() == 1 && callee[0].name == "ArrayList" && args.len() == 1
    ));
}

#[test]
fn parses_proc_members_in_anonymous_struct_type_exprs() {
    let source = r"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size: u64,
                    items: []T,
                    first :: proc(self: ArrayList(T)) T {
                        return self.items.ptr[0]
                    }
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(type_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Return {
        value: Some(super::ExprSyntax::StructType(members, _)),
        ..
    } = &type_proc.body.statements[0]
    else {
        panic!("expected anonymous struct return");
    };
    assert!(matches!(
        members[2],
        StructMemberSyntax::Item(ItemSyntax::Proc(_))
    ));
}

#[test]
fn preserves_complete_expression_extents() {
    for expression in [
        "items[0]",
        "items[1..]",
        "items[1..2]",
        "not flag",
        "^pointer^",
        "try read()",
        "-1 + 2 * 3 < 4 + 5",
        "Choice.value{1}",
        "Choice.empty{}",
    ] {
        let source = format!("main :: proc() {{ return {expression} }}");
        let result = parse(&source);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let ItemSyntax::Proc(proc) = &result.module.items[0] else {
            panic!("expected proc");
        };
        let super::StmtSyntax::Return {
            value: Some(value), ..
        } = &proc.body.statements[0]
        else {
            panic!("expected return expression");
        };
        let span = super::syntax_expr_span(value);
        assert_eq!(&source[span.start..span.end], expression);
    }
}

#[test]
fn parses_comptime_proc_modifier() {
    let source = r"
            Builder :: comptime proc(T: type, size: i32) type {
                return T
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    assert!(proc.comptime);
    assert_eq!(proc.params.len(), 2);
}

#[test]
fn parses_type_calls_with_mixed_comptime_arguments() {
    let source = r"
            main :: proc(list: Array(i32, 4)) u64 {
                return list.len
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::TypeSyntax::Call {
        ref callee,
        ref args,
        ..
    } = proc.params[0].ty
    else {
        panic!("expected type call");
    };
    assert_eq!(callee.len(), 1);
    assert_eq!(callee[0].name, "Array");
    assert_eq!(args.len(), 2);
    assert!(matches!(args[0], super::ExprSyntax::Name(_)));
    assert!(matches!(args[1], super::ExprSyntax::Int(4, _)));
}

#[test]
fn parses_qualified_type_calls() {
    let source = r"
            main :: proc(pair: math.Pair(i32)) i32 {
                return pair.left
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::TypeSyntax::Call {
        ref callee,
        ref args,
        ..
    } = proc.params[0].ty
    else {
        panic!("expected qualified type call");
    };
    assert_eq!(callee.len(), 2);
    assert_eq!(callee[0].name, "math");
    assert_eq!(callee[1].name, "Pair");
    assert_eq!(args.len(), 1);
}

#[test]
fn parses_pointer_and_sequence_types() {
    let source = r"
            main :: proc(items: []mut i32, ptr: ^i32, text: [:0]u8, bytes: ^mut u8) void {
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    assert!(matches!(
        proc.params[0].ty,
        super::TypeSyntax::Slice {
            zero_terminated: false,
            mutable: true,
            ..
        }
    ));
    assert!(matches!(
        proc.params[1].ty,
        super::TypeSyntax::Pointer { .. }
    ));
    assert!(matches!(
        proc.params[2].ty,
        super::TypeSyntax::Slice {
            zero_terminated: true,
            ..
        }
    ));
    assert!(matches!(
        proc.params[3].ty,
        super::TypeSyntax::Pointer { mutable: true, .. }
    ));
}

#[test]
fn parses_qualified_type_paths_and_wrappers() {
    let source = r"
            main :: proc(
                node: ^math.List.Node,
                maybe: ?math.List.Node,
                result: math.ParseError!i32,
            ) void {
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    assert!(matches!(
        proc.params[0].ty,
        super::TypeSyntax::Pointer { ref pointee, .. }
            if matches!(
                pointee.as_ref(),
                super::TypeSyntax::Path { segments, .. }
                    if segments.iter().map(|segment| segment.name.as_str()).collect::<Vec<_>>()
                        == vec!["math", "List", "Node"]
            )
    ));
    assert!(matches!(
        proc.params[1].ty,
        super::TypeSyntax::Option { ref inner, .. }
            if matches!(
                inner.as_ref(),
                super::TypeSyntax::Path { segments, .. }
                    if segments.iter().map(|segment| segment.name.as_str()).collect::<Vec<_>>()
                        == vec!["math", "List", "Node"]
            )
    ));
    assert!(matches!(
        proc.params[2].ty,
        super::TypeSyntax::ErrorUnion { ref error, ref payload, .. }
            if matches!(
                error.as_ref(),
                super::TypeSyntax::Path { segments, .. }
                    if segments.iter().map(|segment| segment.name.as_str()).collect::<Vec<_>>()
                        == vec!["math", "ParseError"]
            ) && (matches!(
                payload.as_ref(),
                super::TypeSyntax::Named { name, .. } if name == "i32"
            ) || matches!(
                payload.as_ref(),
                super::TypeSyntax::Builtin {
                    kind: super::BuiltinTypeSyntax::I32,
                    ..
                }
            ))
    ));
}

#[test]
fn parses_arrays_of_typed_value_literals() {
    for value in [
        "[Options.{key: 1}, Options.{key: 2}]",
        "[std.build.TargetOptions.{target: 1}]",
        "[[Options.{key: 1}]]",
        "[Flags.{read, write}]",
    ] {
        let result = parse(&format!("values :: {value}"));
        assert!(
            result.diagnostics.is_empty(),
            "{value}: {:?}",
            result.diagnostics
        );
        let ItemSyntax::Const(item) = &result.module.items[0] else {
            panic!("expected constant");
        };
        assert!(
            matches!(item.value, super::ExprSyntax::ArrayValue(..)),
            "{value}"
        );
    }
}

#[test]
fn parses_typed_struct_value_literals() {
    let source = r"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : Vec2 : Vec2.{
                    y: 2,
                    x: 1,
                }
                return point.x
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(binding) = &main_proc.body.statements[0] else {
        panic!("expected binding");
    };
    let super::ExprSyntax::StructValue(super::TypeSyntax::Named { ref name, .. }, ref fields, _) =
        binding.value
    else {
        panic!("expected struct value literal");
    };
    assert_eq!(name, "Vec2");
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].name, "y");
    assert_eq!(fields[1].name, "x");
}

#[test]
fn parses_match_statements() {
    let source = r"
            main :: proc(value: bool) i32 {
                match value {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
        panic!("expected match statement");
    };
    assert_eq!(match_stmt.arms.len(), 2);
    assert!(matches!(
        match_stmt.arms[0].pattern,
        super::MatchPatternSyntax::Bool(true, _)
    ));
    assert!(matches!(
        match_stmt.arms[1].pattern,
        super::MatchPatternSyntax::Wildcard(_)
    ));
}

#[test]
fn parses_integer_range_match_patterns() {
    let source = r"
            main :: proc(value: i32) i32 {
                match value {
                    1..<4 => { return 1 }
                    4..=8 => { return 2 }
                    _ => { return 0 }
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
        panic!("expected match statement");
    };
    assert!(matches!(
        match_stmt.arms[0].pattern,
        super::MatchPatternSyntax::IntRange {
            start: 1,
            end: 4,
            inclusive: false,
            ..
        }
    ));
    assert!(matches!(
        match_stmt.arms[1].pattern,
        super::MatchPatternSyntax::IntRange {
            start: 4,
            end: 8,
            inclusive: true,
            ..
        }
    ));
}

#[test]
fn parses_for_range_and_slice_statements() {
    let source = r#"
            main :: proc(items: []string) i32 {
                for 0..<10 |index| {
                    value := index
                }
                for items |index, item| {
                    match item {
                        "x" => {
                            return 1
                        }
                        _ => {
                        }
                    }
                }
                return 0
            }
        "#;

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::For(range_for) = &main_proc.body.statements[0] else {
        panic!("expected for statement");
    };
    assert!(matches!(
        range_for.source,
        super::ForSourceSyntax::Range {
            inclusive: false,
            ..
        }
    ));
    assert_eq!(range_for.bindings.len(), 1);

    let super::StmtSyntax::For(slice_for) = &main_proc.body.statements[1] else {
        panic!("expected slice for statement");
    };
    assert!(matches!(
        slice_for.source,
        super::ForSourceSyntax::Expr(super::ExprSyntax::Name(_))
    ));
    assert_eq!(slice_for.bindings.len(), 2);
}

#[test]
fn parses_while_statements() {
    let source = r"
            main :: proc() i32 {
                keep_going : bool = true
                while keep_going {
                    keep_going = false
                }
                return 0
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::While(while_stmt) = &main_proc.body.statements[1] else {
        panic!("expected while statement");
    };
    assert!(matches!(while_stmt.condition, super::ExprSyntax::Name(_)));
}

#[test]
fn parses_defer_blocks() {
    let source = r"
            main :: proc() void {
                value : mut i32 = 1
                defer {
                    value = 2
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Defer { block, .. } = &main_proc.body.statements[1] else {
        panic!("expected defer statement");
    };
    assert_eq!(block.statements.len(), 1);
}

#[test]
fn parses_break_and_continue() {
    let source = r"
            main :: proc() void {
                while true {
                    continue
                    break
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::While(while_stmt) = &main_proc.body.statements[0] else {
        panic!("expected while statement");
    };
    assert!(matches!(
        while_stmt.body.statements[0],
        super::StmtSyntax::Continue { .. }
    ));
    assert!(matches!(
        while_stmt.body.statements[1],
        super::StmtSyntax::Break { .. }
    ));
}

#[test]
fn parses_option_types_and_match_patterns() {
    let source = r"
            Node :: struct {
                next : ?^Node,
            }

            main :: proc(value: ?i32) i32 {
                match value {
                    Some(item) => {
                        return item
                    }
                    None => {
                        return 0
                    }
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Struct(node) = &result.module.items[0] else {
        panic!("expected struct");
    };
    assert!(matches!(
        node.members[0],
        StructMemberSyntax::Field(super::FieldSyntax {
            ty: super::TypeSyntax::Option { .. },
            ..
        })
    ));

    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    assert!(matches!(
        main_proc.params[0].ty,
        super::TypeSyntax::Option { .. }
    ));
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
        panic!("expected match");
    };
    assert!(matches!(
        match_stmt.arms[0].pattern,
        super::MatchPatternSyntax::OptionSome {
            ref payload,
            ..
        } if matches!(payload.as_ref(), super::MatchPatternSyntax::Binding(_, _))
    ));
    assert!(matches!(
        match_stmt.arms[1].pattern,
        super::MatchPatternSyntax::OptionNone(_)
    ));
}

#[test]
fn parses_tag_declarations_constructors_and_patterns() {
    let source = r"
            MyTag :: tag {
                num : i32,
                float : f32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .float |_| => {
                        return 0
                    }
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Tag(tag) = &result.module.items[0] else {
        panic!("expected tag");
    };
    assert_eq!(tag.variants.len(), 2);
    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(binding) = &main_proc.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        binding.value,
        super::ExprSyntax::TagValue(_, _, _)
    ));
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[1] else {
        panic!("expected match");
    };
    assert!(matches!(
        match_stmt.arms[0].pattern,
        super::MatchPatternSyntax::TagVariant { ref name, payload: Some(_), .. } if name == "num"
    ));
    assert!(matches!(
        match_stmt.arms[1].pattern,
        super::MatchPatternSyntax::TagVariant { ref name, payload: Some(_), .. } if name == "float"
    ));
}

#[test]
fn parses_empty_tag_variant_construction_and_pattern() {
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

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(binding) = &main_proc.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        binding.value,
        super::ExprSyntax::TagValue(_, None, _)
    ));
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[1] else {
        panic!("expected match");
    };
    assert!(matches!(
        match_stmt.arms[0].pattern,
        super::MatchPatternSyntax::TagVariant { ref name, payload: None, .. } if name == "empty"
    ));
}

#[test]
fn parses_recursive_match_patterns_and_guards() {
    let source = r"
        Payload :: struct { code: i32 }
        Message :: tag { payload: Payload }

        main :: proc(value: ?Message) i32 {
            match value {
                Some(.payload |{ code: code }|) if code == 7 => {
                    return code
                }
                _ => {
                    return 0
                }
            }
        }
    ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[2] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
        panic!("expected match");
    };
    let super::MatchPatternSyntax::OptionSome { payload, .. } = &match_stmt.arms[0].pattern else {
        panic!("expected Some payload pattern");
    };
    let super::MatchPatternSyntax::TagVariant {
        name,
        payload: Some(payload),
        ..
    } = payload.as_ref()
    else {
        panic!("expected nested tag payload pattern");
    };
    assert_eq!(name, "payload");
    assert!(matches!(
        payload.as_ref(),
        super::MatchPatternSyntax::Struct { fields, .. }
            if matches!(fields.as_slice(), [field]
                if field.name == "code"
                    && matches!(field.pattern, super::MatchPatternSyntax::Binding(ref name, _)
                        if name == "code"))
    ));
    assert!(match_stmt.arms[0].guard.is_some());
}

#[test]
fn parses_error_declarations_and_bare_variant_values() {
    let source = r"
            MyError :: error {
                not_found,
                bad_input,
            }

            main :: proc() MyError {
                return MyError.not_found
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Error(error) = &result.module.items[0] else {
        panic!("expected error item");
    };
    assert_eq!(error.variants.len(), 2);
    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Return {
        value: Some(super::ExprSyntax::Field(_, field)),
        ..
    } = &main_proc.body.statements[0]
    else {
        panic!("expected bare error variant field expression");
    };
    assert_eq!(field.name, "not_found");
}

#[test]
fn parses_protocol_declarations() {
    let result = parse(
        r"
            Writer :: protocol {
                write :: proc(bytes: []u8) u64
                flush :: proc() void
            }

            copy :: proc(T: @conforms(Writer)) void {
            }
            ",
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Protocol(protocol) = &result.module.items[0] else {
        panic!("expected protocol");
    };
    assert_eq!(protocol.name, "Writer");
    assert_eq!(protocol.methods.len(), 2);
    assert_eq!(protocol.methods[0].name, "write");
    assert_eq!(protocol.methods[0].params.len(), 1);
    assert!(protocol.methods[0].body.statements.is_empty());
    assert_eq!(protocol.methods[1].name, "flush");
    let ItemSyntax::Proc(proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    assert!(matches!(
        proc.params[0].ty,
        super::TypeSyntax::BuiltinCall { .. }
    ));
}

#[test]
fn parses_explicit_dynamic_protocol_types_and_values() {
    let result = parse(
        r"
            Writer :: protocol { write :: proc(self: ^mut Self, value: i32) i32 }
            AnyWriter :: @protocol(Writer)
            erase :: proc(writer: ^mut u8) AnyWriter {
                return @protocol(Writer, writer)
            }
        ",
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Const(alias) = &result.module.items[1] else {
        panic!("expected dynamic protocol type alias");
    };
    let super::ExprSyntax::Call(callee, args, _) = &alias.value else {
        panic!("expected @protocol type call");
    };
    assert_eq!(args.len(), 1);
    assert!(matches!(
        callee.as_ref(),
        super::ExprSyntax::Builtin(builtin) if builtin.kind == super::BuiltinKind::Protocol
    ));
}

#[test]
fn parses_direct_tag_constructors_in_match_scrutinees() {
    let source = r"
            MyTag :: tag {
                num : i32,
                empty : void,
            }

            main :: proc() i32 {
                match MyTag.num{7} {
                    .num |item| => {
                        return item
                    }
                    .empty => {
                        return 0
                    }
                }
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(main_proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Match(match_stmt) = &main_proc.body.statements[0] else {
        panic!("expected match");
    };
    assert!(matches!(
        match_stmt.value,
        super::ExprSyntax::TagValue(_, _, _)
    ));
}

#[test]
fn parses_error_union_types() {
    let source = r"
            MyError :: error {
                not_found,
            }

            parse :: proc() MyError!i32 {
                return 0
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    assert!(matches!(
        proc.return_type,
        Some(super::TypeSyntax::ErrorUnion { .. })
    ));
}

#[test]
fn rejects_old_typed_mutable_binding_syntax() {
    let source = r"
            main :: proc() {
                count : mut i32 : 0
            }
        ";

    let result = parse(source);
    assert!(!result.diagnostics.is_empty());
}

#[test]
fn parses_try_catch_and_give() {
    let source = r"
            MyError :: error {
                not_found,
            }

            main :: proc() i32 {
                value := try parse()
                other := parse() catch |err| {
                    match err {
                        .not_found => {
                            give 2
                        }
                    }
                }
                return other
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[1] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(first) = &proc.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(first.value, super::ExprSyntax::Try(_, _)));
    let super::StmtSyntax::Binding(second) = &proc.body.statements[1] else {
        panic!("expected binding");
    };
    let super::ExprSyntax::Catch { block, .. } = &second.value else {
        panic!("expected catch");
    };
    assert!(matches!(block.statements[0], super::StmtSyntax::Match(_)));
}

#[test]
fn parses_orelse() {
    let source = r"
            main :: proc() i32 {
                maybe : ?i32 = None
                value := maybe orelse 2
                return value
            }
        ";

    let result = parse(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let ItemSyntax::Proc(proc) = &result.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(binding) = &proc.body.statements[1] else {
        panic!("expected binding");
    };
    assert!(matches!(binding.value, super::ExprSyntax::OrElse(_, _, _)));
}

#[test]
fn parses_indexed_assignment_targets() {
    let source = "main :: proc() { items[0] = 1 }";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let super::ItemSyntax::Proc(proc) = &parsed.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Assign(assign) = &proc.body.statements[0] else {
        panic!("expected assignment");
    };
    assert!(matches!(
        assign.target.projections.as_slice(),
        [super::PlaceProjectionSyntax::Index(
            super::ExprSyntax::Int(0, _),
            _
        )]
    ));
}

#[test]
fn parses_not_and_rotate_operators() {
    let source = "main :: proc() { value := not false bRotL 1 }";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
}

#[test]
fn parses_float_literals_and_ordered_comparisons() {
    let source = r"
            main :: proc() {
                edge : bool = 1.0 <. 2.0
                sum : f32 = 0.5 +. 1.5 *. 2.0
            }
        ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Proc(proc) = &parsed.module.items[0] else {
        panic!("expected proc");
    };
    let super::StmtSyntax::Binding(first) = &proc.body.statements[0] else {
        panic!("expected first binding");
    };
    assert!(matches!(
        first.value,
        super::ExprSyntax::Binary(_, super::BinaryOpSyntax::FloatLt, _, _)
    ));
    let super::StmtSyntax::Binding(second) = &proc.body.statements[1] else {
        panic!("expected second binding");
    };
    assert!(matches!(
        second.value,
        super::ExprSyntax::Binary(_, super::BinaryOpSyntax::FloatAdd, _, _)
    ));
}

#[test]
fn parses_extern_proc_signature_type() {
    let source = r#"puts :: @extern(.c, "puts", proc(value: ^u8) i32)"#;
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Const(item) = &parsed.module.items[0] else {
        panic!("expected const");
    };
    let super::ExprSyntax::Call(_, args, _) = &item.value else {
        panic!("expected call");
    };
    assert!(matches!(
        args[2],
        super::ExprSyntax::Type(super::TypeSyntax::Proc { .. })
    ));
}

#[test]
fn parses_cast_builtin_type_argument() {
    let source = r"value :: @ptrCast([*]mut i32, items)";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Const(item) = &parsed.module.items[0] else {
        panic!("expected const");
    };
    let super::ExprSyntax::Call(_, args, _) = &item.value else {
        panic!("expected call");
    };
    assert!(matches!(
        args[0],
        super::ExprSyntax::Type(super::TypeSyntax::UnknownArray { .. })
    ));
}

#[test]
fn parses_top_level_builtin_directive_item() {
    let source = r#"@linkSystemLibrary(.linux, "m")"#;
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert!(matches!(
        parsed.module.items[0],
        super::ItemSyntax::Directive(super::DirectiveSyntax { .. })
    ));
}

#[test]
fn parses_public_top_level_and_nested_declarations() {
    let parsed = parse(
        r"
            pub Api :: struct {
                pub value :: 42
                hidden :: 7
            }
        ",
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Public { item, .. } = &parsed.module.items[0] else {
        panic!("expected public top-level declaration");
    };
    let ItemSyntax::Struct(item) = item.as_ref() else {
        panic!("expected struct declaration");
    };
    assert!(matches!(
        item.members[0],
        super::StructMemberSyntax::Item(ItemSyntax::Public { .. })
    ));
    assert!(matches!(
        item.members[1],
        super::StructMemberSyntax::Item(ItemSyntax::Const(_))
    ));
}

#[test]
fn rejects_public_fields_and_directives() {
    for source in [
        "Api :: struct { pub value: i32 }",
        "pub @linkSystemLibrary(.linux, \"m\")",
    ] {
        let parsed = parse(source);
        assert!(!parsed.diagnostics.is_empty(), "{source}");
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.span.is_some())
        );
    }
}

#[test]
fn parses_declaration_level_test_bodies() {
    let source = r#"test "parser accepts ranges" {
        check(true)
    }"#;
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ItemSyntax::Test(test) = &parsed.module.items[0] else {
        panic!("expected declaration-level test");
    };
    assert_eq!(test.display_name, "parser accepts ranges");
    assert_eq!(&source[test.span.start..test.span.end], source);
    assert_eq!(
        &source[test.body_span.start..test.body_span.end],
        "{\n        check(true)\n    }"
    );
    assert_eq!(test.body.statements.len(), 1);
}

#[test]
fn rejects_malformed_declaration_level_tests_with_locations() {
    for source in ["test name {}", "test \"name\"", "pub test \"name\" {}"] {
        let parsed = parse(source);
        assert!(!parsed.diagnostics.is_empty(), "{source}");
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.span.is_some())
        );
    }
}

#[test]
fn parses_atomic_types_operations_and_orderings() {
    let source = r"
        main :: proc() i32 {
            value : mut @atomic(i32) = @atomicInit(i32, 1)
            previous : i32 = @atomicExchange(^value, 2, .acq_rel)
            return @atomicLoad(^value, .acquire) + previous
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
}

#[test]
fn parses_asm_statements_across_lines_with_all_arrays() {
    let source = r#"
        main :: proc() i64 {
            a : mut i64 = 6
            b : mut i64 = 7
            sum : mut i64 = 0
            @asm(
                [
                    "movq $1, $0",
                    "addq $2, $0",
                ],
                [
                    out ("rax") sum,
                    in ("rdi") a,
                    in ("rsi") b,
                ],
                ["memory", "rcx"],
                [.noreturn],
            )
        }
    "#;
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    match &parsed.module.items[0] {
        ItemSyntax::Proc(proc) => match &proc.body.statements[3] {
            super::StmtSyntax::Asm(asm) => {
                assert_eq!(asm.operands.len(), 3);
                assert_eq!(asm.clobbers.len(), 2);
                assert!(asm.noreturn);
                assert!(!asm.contract.trusted());
                assert_eq!(asm.template_lines, ["movq $1, $0", "addq $2, $0"]);
            }
            other => panic!("expected asm statement, found {other:?}"),
        },
        _ => panic!("expected proc"),
    }
}

#[test]
fn asm_arrays_accept_empty_groups_and_trailing_commas() {
    for call in [
        r#"@asm(["nop"], [], [])"#,
        r#"@asm(["nop",], [], [],)"#,
        r#"@asm(["nop"], [], [], [])"#,
        r#"@asm(["ud2"], [], ["memory",], [.noreturn,],)"#,
        r#"@asm(["nop"], [], [], [.non_recursive])"#,
        r#"@asm(["nop"], [], [], [.non_recursive, .noreturn])"#,
    ] {
        let parsed = parse(&format!("main :: proc() void {{ {call} }}"));
        assert!(
            parsed.diagnostics.is_empty(),
            "{call}: {:?}",
            parsed.diagnostics
        );
    }
}

#[test]
fn asm_rejects_mixed_clauses_and_malformed_arrays_at_source_locations() {
    for call in [
        r#"@asm(["nop"], in("rax") value)"#,
        r#"@asm(["nop"])"#,
        r#"@asm(["nop"], [])"#,
        r#"@asm(["nop"], [], clobber("memory"))"#,
        r#"@asm(["nop"], [], [], noreturn)"#,
        r#"@asm(["nop"], [], [], [.unknown])"#,
        r#"@asm(["nop"], [], [], [.noreturn, .noreturn])"#,
        r#"@asm(["nop"], [], [], [.non_recursive, .non_recursive])"#,
        r#"@asm(["nop"], [in("rax") value out("rdx") value], [])"#,
        r#"@asm(["nop"], [], ["memory" "rcx"])"#,
        r#"@asm(["nop"], [], [], [], [])"#,
        r#"@asm(["nop"], [)"#,
    ] {
        let parsed = parse(&format!("main :: proc() void {{ {call} }}"));
        assert!(!parsed.diagnostics.is_empty(), "{call}");
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.span.is_some()),
            "{call}"
        );
    }
}

#[test]
fn asm_records_the_declared_recursion_contract() {
    for (call, trusted) in [
        (r#"@asm(["nop"], [], [])"#, false),
        (r#"@asm(["nop"], [], [], [.non_recursive])"#, true),
        (r#"@asm(["nop"], [], [], [.noreturn])"#, false),
    ] {
        let parsed = parse(&format!("main :: proc() void {{ {call} }}"));
        assert!(parsed.diagnostics.is_empty(), "{call}");
        let ItemSyntax::Proc(proc) = &parsed.module.items[0] else {
            panic!("expected proc for {call}");
        };
        let super::StmtSyntax::Asm(asm) = &proc.body.statements[0] else {
            panic!("expected asm statement for {call}");
        };
        assert_eq!(asm.contract.trusted(), trusted, "{call}");
    }
}
