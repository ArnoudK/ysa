use super::helpers::*;
use crate::*;

#[test]
fn marks_mutable_parameters_and_const_values() {
    let source = r"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
                value :: 1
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
    match &analyzed.module.decls[1] {
        Decl::Proc(proc) => {
            assert_eq!(
                proc.source_name.span.start,
                source.find("main :: proc").required()
            );
            assert!(proc.params[0].binding.mutable);
            assert_eq!(
                proc.params[0].name.span,
                proc.params[0].binding.definition_span
            );
            assert_eq!(proc.params[0].mode, ParamMode::Runtime);
            match &proc.body.statements[0] {
                Stmt::Bind { value, .. } => {
                    assert_eq!(value.const_value, Some(Value::Int(1)));
                }
                _ => panic!("expected binding"),
            }
        }
        _ => panic!("expected proc"),
    }
    assert_eq!(analyzed.module.root_container, ContainerId(0));
    assert_eq!(
        analyzed.module.canonical_path,
        CanonicalPath::new(ModuleKey::SourcePath("src/main.ysa".to_string().into()))
    );
    assert_eq!(
        match &analyzed.module.decls[0] {
            Decl::Struct(item) => {
                assert_eq!(
                    item.source_name.span.start,
                    source.find("Vec2 :: struct").required()
                );
                item.canonical_path.mangle()
            }
            _ => unreachable!(),
        },
        "src/main.ysa::Vec2"
    );
    assert_eq!(analyzed.module.containers[0].kind, ContainerKind::Module);
    assert_eq!(analyzed.module.containers[1].kind, ContainerKind::Struct);
}
#[test]
fn local_resolved_names_keep_binding_definition_spans() {
    let source = r"
            main :: proc() i64 {
                value :: 1
                return value
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );

    let Decl::Proc(proc) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::Return {
        value: Some(value), ..
    } = &proc.body.statements[1]
    else {
        panic!("expected return value");
    };
    let resolved = value
        .resolved_to
        .as_ref()
        .required_with("local name must resolve");
    assert_eq!(resolved.name, "value");
    assert_eq!(
        resolved.definition_span.start,
        source.find("value :: 1").required()
    );
}
#[test]
fn resolves_this_inside_struct_containers_only() {
    let source = r"
            Vec2 :: struct {
                size_of_self :: proc() type {
                    return @This()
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

    let Decl::Proc(proc) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Return {
        value: Some(expr), ..
    } = &proc.body.statements[0]
    else {
        panic!("expected return");
    };
    assert_eq!(expr.ty, Type::Type);
    assert!(
        matches!(expr.const_value, Some(Value::Type(Type::Aggregate(ref aggregate))) if aggregate.is_resolved() && aggregate.name.as_ref() == "Vec2")
    );
}
#[test]
fn resolves_container_const_values() {
    let source = r"
            Bar :: struct {
                Foo :: 42
            }

            main :: proc() i32 {
                return Bar.Foo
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

    let Decl::Const(item) = &analyzed.module.decls[1] else {
        panic!("expected const decl");
    };
    assert_eq!(item.ty, Type::ConstInt);
    assert_eq!(item.value.const_value, Some(Value::Int(42)));

    let Decl::Proc(proc) = &analyzed.module.decls[2] else {
        panic!("expected proc");
    };
    let Stmt::Return {
        value: Some(expr), ..
    } = &proc.body.statements[0]
    else {
        panic!("expected return");
    };
    assert_eq!(expr.const_value, Some(Value::Int(42)));
}
#[test]
fn collects_protocol_declarations() {
    let source = r"
        Writer :: protocol {
            write :: proc(bytes: []u8) u64
            flush :: proc() void
        }

        copy :: proc(T: @conforms(Writer)) void {
        }
        ";
    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Protocol(protocol) = &analyzed.module.decls[0] else {
        panic!("expected protocol declaration");
    };
    assert_eq!(protocol.name, "Writer");
    assert_eq!(protocol.methods.len(), 2);
    assert_eq!(protocol.methods[0].name, "write");
    assert_eq!(protocol.methods[0].params[0].binding.ty.display(), "[]u8");
    assert_eq!(protocol.methods[0].return_type, Type::U64);
    assert_eq!(analyzed.module.containers[1].kind, ContainerKind::Protocol);
    assert_eq!(analyzed.module.containers[1].members.len(), 2);
    let Decl::Proc(proc) = &analyzed.module.decls[1] else {
        panic!("expected proc declaration");
    };
    assert_eq!(proc.params[0].constraints.len(), 1);
    assert_eq!(proc.params[0].constraints[0].protocol_name, "Writer");
    assert_eq!(
        proc.params[0].constraints[0].name.span.start,
        source.find("Writer))").required()
    );
    assert_eq!(
        proc.params[0].constraints[0].protocol_decl_id,
        Some(protocol.decl_id)
    );
}

#[test]
fn dynamic_protocol_erasure_rejects_stack_objects_and_missing_methods() {
    let source = r"
        Writer :: protocol { write :: proc(self: ^mut Self, value: i32) i32 }
        AnyWriter :: @protocol(Writer)
        Empty :: struct {}

        main :: proc(object: ^mut Empty) void {
            empty : mut Empty = Empty.{}
            first : AnyWriter = @protocol(Writer, ^empty)
            second : AnyWriter = @protocol(Writer, object)
        }
    ";
    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| {
            diagnostic.message.contains("non-stack object pointer") && diagnostic.span.is_some()
        }),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(analyzed.diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::ProtocolMissingMethod { protocol, method, .. }
            if protocol == "Writer" && method == "write" && diagnostic.span.is_some()
    )));
}
#[test]
fn invalid_container_and_protocol_diagnostics_are_structured() {
    let source = r"
        Writer :: protocol {
            write :: proc(bytes: []u8) u64
        }

        Empty :: struct {
        }

        BadWriter :: struct {
            write :: proc(self: BadWriter) void {
            }
        }

        use_writer :: proc(T: @conforms(Writer), value: T) void {
        }

        main :: proc() void {
            number :: 1
            bad_member :: number.value()
            empty : Empty = Empty.{}
            bad : BadWriter = BadWriter.{}
            use_writer(Empty, empty)
            use_writer(BadWriter, bad)
        }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownContainer { name } if name == "number" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ProtocolMissingMethod {
                ty,
                protocol,
                method,
            } if ty == "Empty" && protocol == "Writer" && method == "write" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::ProtocolMethodSignatureMismatch {
                ty,
                protocol,
                method,
            } if ty == "BadWriter" && protocol == "Writer" && method == "write" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn resolves_top_level_this_alias() {
    let source = r"
            Name :: @This()

            get_name :: proc() type {
                return Name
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

    let Decl::Const(item) = &analyzed.module.decls[0] else {
        panic!("expected const decl");
    };
    assert_eq!(
        item.value.const_value,
        Some(Value::Type(Type::Module(CanonicalPath::new(
            ModuleKey::SourcePath("src/main.ysa".to_string().into(),)
        ))))
    );
}
#[test]
fn collects_type_references_to_struct_containers() {
    let source = r"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc(
                input: mut Vec2,
            ) Vec2 {
                point : Vec2 : input
                return point
            }
        ";

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/test.ysa".to_string().into());
    let heads = collect_decl_heads(&parsed.module, &module_key);
    let struct_table = collect_struct_table_from_heads(heads.iter());
    let decl_table = collect_decl_table(heads.iter(), ModuleId(0));
    let imports = ModuleRegistry::new(std::sync::Arc::new(test_module_roots()));
    let refs = collect_type_references(
        &parsed.module,
        &struct_table,
        &decl_table,
        TypeReferenceModule {
            module_key: &module_key,
            imports: &imports,
        },
    );
    assert_eq!(refs.len(), 3);
    assert!(refs.iter().all(|reference| reference.name == "Vec2"));
    assert!(
        refs.iter()
            .all(|reference| reference.definition_module == module_key)
    );
    assert!(refs.iter().all(
        |reference| reference.definition_span.start == source.find("Vec2 :: struct").required()
    ));
}
#[test]
fn local_struct_aliases_can_be_reused_in_later_local_type_fields() {
    let source = r"
            Wrap :: comptime proc(T: type) type {
                Inner :: struct {
                    value: T,
                }
                Outer :: struct {
                    inner: Inner,
                }
                return Outer
            }

            main :: proc(item: Wrap(i32)) u64 {
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/generated.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Struct(wrap) = analyzed
        .module
        .decls
        .iter()
        .find(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::Wrap(i32)"#))
        .required_with("generated Wrap(i32) struct")
    else {
        unreachable!();
    };
    assert!(
        matches!(wrap.fields[0].ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == r#"source:"src/generated.ysa"::Wrap(i32)::Inner"#)
    );
}
#[test]
fn structs_use_c_style_field_order_and_padding_by_default() {
    let source = r"
            Demo :: struct {
                a : u8,
                b : u64,
                c : u16,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/layout.ysa".to_string().into()),
    );
    let table = collect_struct_table_from_heads(heads.iter());
    let layout = &table.get("Demo").required().layout;
    assert_eq!(layout.align, 8);
    assert_eq!(layout.size, 24);
    assert_eq!(layout.fields[0].name, "a");
    assert_eq!(layout.fields[0].offset, 0);
    assert_eq!(layout.fields[1].name, "b");
    assert_eq!(layout.fields[1].offset, 8);
    assert_eq!(layout.fields[2].name, "c");
    assert_eq!(layout.fields[2].offset, 16);
}

#[test]
fn array_fields_of_local_aggregates_use_the_element_layout() {
    let source = r"
            Pair :: struct {
                low : u16,
                high : u64,
            }
            Holder :: struct {
                first : u8,
                pairs : [3]Pair,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/layout.ysa".to_string().into()),
    );
    let table = collect_struct_table_from_heads(heads.iter());
    let layout = &table.get("Holder").required().layout;
    assert_eq!(layout.align, 8);
    assert_eq!(layout.size, 56);
    assert_eq!(layout.fields[1].name, "pairs");
    assert_eq!(layout.fields[1].offset, 8);
    assert_eq!(layout.fields[1].size, 48);
}

#[test]
fn scalar_unions_overlap_members_and_use_maximum_layout() {
    let source = r"
            Value :: union {
                byte : u8,
                wide : u64,
                half : u16,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/layout.ysa".to_string().into()),
    );
    let table = collect_struct_table_from_heads(heads.iter());
    let layout = &table.get("Value").required().layout;

    assert_eq!(layout.size, 8);
    assert_eq!(layout.align, 8);
    assert_eq!(
        layout
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field.offset, field.size, field.align))
            .collect::<Vec<_>>(),
        vec![("byte", 0, 1, 1), ("wide", 0, 8, 8), ("half", 0, 2, 2)]
    );
}

#[test]
fn union_layout_rejects_empty_and_non_scalar_members_at_their_declarations() {
    let source = r"
            Payload :: struct {
                value : u64,
            }
            Empty :: union {}
            AggregateMember :: union {
                nested : Payload,
            }
            ArrayMember :: union {
                bytes : [4]u8,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/layout.ysa".to_string().into()),
    );
    let diagnostics = validate_struct_layouts_from_heads(heads.iter());

    assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    for (message_fragment, source_fragment) in [
        ("a union requires at least one member", "Empty"),
        ("member `nested` has unsupported type `Payload`", "nested"),
        ("member `bytes` has unsupported type `[4]u8`", "bytes"),
    ] {
        let diagnostic = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains(message_fragment))
            .required_with(message_fragment);
        assert_eq!(
            diagnostic.span.map(|span| span.start),
            Some(source.find(source_fragment).required())
        );
    }
}

#[test]
fn nested_structs_and_builtin_views_have_layouts() {
    let source = r"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/layout.ysa".to_string().into()),
    );
    let table = collect_struct_table_from_heads(heads.iter());
    let vec2_ty = Type::Aggregate(
        table
            .aggregate_type("Vec2")
            .required_with("Vec2 aggregate type"),
    );
    let vec2 =
        layout_of_type(&vec2_ty, &table, default_target_layout()).required_with("Vec2 layout");
    let slice = layout_of_type(
        &Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: false,
        },
        &table,
        default_target_layout(),
    )
    .required_with("slice layout");
    let string = layout_of_type(&Type::String, &table, default_target_layout())
        .required_with("string layout");

    assert_eq!(vec2.size, 8);
    assert_eq!(vec2.align, 4);
    assert_eq!(slice.size, 16);
    assert_eq!(slice.align, 8);
    assert_eq!(string.size, 16);
    assert_eq!(string.align, 8);
}
#[test]
fn reports_recursive_struct_layouts_as_diagnostics() {
    let source = r"
            Node :: struct {
                next : Node,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let diagnostics = validate_struct_layouts_from_heads(heads.iter());

    assert!(diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::RecursiveStructLayout { struct_name }
            if struct_name == "Node" && diagnostic.span.is_some()
    )));
}
#[test]
fn unsupported_struct_fields_do_not_panic_while_collecting_layouts() {
    let source = r"
            Metadata :: struct {
                value : type,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let diagnostics = validate_struct_layouts_from_heads(heads.iter());
    assert!(diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::UnsupportedCLayoutField { struct_name, field_name }
            if struct_name == "Metadata" && field_name == "value" && diagnostic.span.is_some()
    )));

    let table = collect_struct_table_from_heads(heads.iter());
    assert!(table.aggregate_type("Metadata").is_none());
}
#[test]
fn allows_recursive_structs_through_pointer_fields() {
    let source = r"
            Node :: struct {
                value : i32,
                next : ^Node,
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let diagnostics = validate_struct_layouts_from_heads(heads.iter());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let table = collect_struct_table_from_heads(heads.iter());
    let node_ty = Type::Aggregate(
        table
            .aggregate_type("Node")
            .required_with("Node aggregate type"),
    );
    let node =
        layout_of_type(&node_ty, &table, default_target_layout()).required_with("Node layout");
    assert_eq!(node.align, 8);
    assert_eq!(node.size, 16);
}
#[test]
fn rejects_immutable_pointer_values_for_mut_pointer_fields() {
    let source = r"
            Tail :: struct {
                value : i32,
            }

            Node :: struct {
                next : ^mut Tail,
            }

            main :: proc() i32 {
                tail : Tail = Tail.{
                    value: 1,
                }
                ptr : ^Tail : ^tail
                node : Node = Node.{
                    next: ptr,
                }
                return 0
            }
        ";

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("field `next` expects `^mut Tail` but got `^Tail`")),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn invalid_struct_literal_diagnostics_are_structured() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : bool,
            }

            main :: proc() i32 {
                bad_pair :: Pair.{
                    left: true,
                    left: 1,
                    extra: 2,
                }
                not_struct :: i32.{
                    value: 1,
                }
                return 0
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
            DiagnosticKind::StructFieldTypeMismatch {
                field,
                expected,
                actual,
                ..
            } if field == "left" && expected == "i32" && actual == "bool"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::DuplicateStructField { field } if field == "left"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::UnknownStructField { structure, field }
                if structure == "Pair" && field == "extra"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::MissingStructField { structure, field }
                if structure == "Pair" && field == "right"
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::InvalidStructLiteralTarget { actual } if actual == "i32"
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn classifies_supported_native_c_aggregate_shapes() {
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Color",
            &[Type::U8, Type::U8, Type::U8, Type::U8],
            Target::LINUX_X86_64
        )
        .required(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: 4 })
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Pair",
            &[
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: false,
                },
                Type::U64,
            ],
            Target::LINUX_X86_64
        )
        .required(),
        NativeCAggregatePassMode::Split(vec![
            NativeCAbiRegisterKind::Integer { size: 8 },
            NativeCAbiRegisterKind::Integer { size: 8 },
        ])
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Vector2",
            &[Type::F32, Type::F32],
            Target::LINUX_X86_64
        )
        .required(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Vector2F32)
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Rectangle",
            &[Type::F32, Type::F32, Type::F32, Type::F32],
            Target::LINUX_X86_64
        )
        .required(),
        NativeCAggregatePassMode::Split(vec![
            NativeCAbiRegisterKind::Vector2F32,
            NativeCAbiRegisterKind::Vector2F32,
        ])
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Flags",
            &[Type::Bool, Type::I32],
            Target::LINUX_X86_64
        )
        .required(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: 8 })
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Mixed",
            &[Type::F32, Type::I32],
            Target::LINUX_X86_64
        )
        .required(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: 8 })
    );
}

#[test]
fn classifies_native_c_aggregate_returns_by_target() {
    assert_eq!(
        classify_native_c_aggregate_fields_return_mode(
            "Bytes3",
            &[Type::U8, Type::U8, Type::U8],
            Target::LINUX_X86_64,
        )
        .required(),
        NativeCAggregateReturnMode::Registers(NativeCAggregatePassMode::Direct(
            NativeCAbiRegisterKind::Integer { size: 3 },
        ))
    );
    assert_eq!(
        classify_native_c_aggregate_fields_return_mode(
            "Large",
            &[Type::U64, Type::U64, Type::U64],
            Target::LINUX_X86_64,
        )
        .required(),
        NativeCAggregateReturnMode::Indirect { size: 24, align: 8 }
    );
    assert_eq!(
        classify_native_c_aggregate_fields_return_mode(
            "Hfa",
            &[Type::F32, Type::F32, Type::F32, Type::F32],
            Target::LINUX_AARCH64,
        )
        .required(),
        NativeCAggregateReturnMode::Aggregate
    );
    assert_eq!(
        classify_native_c_aggregate_fields_return_mode(
            "Mixed",
            &[Type::F32, Type::I32],
            Target::LINUX_AARCH64,
        )
        .required(),
        NativeCAggregateReturnMode::Registers(NativeCAggregatePassMode::Direct(
            NativeCAbiRegisterKind::Integer { size: 8 },
        ))
    );
    assert_eq!(
        classify_native_c_aggregate_fields_return_mode(
            "Large",
            &[Type::U64, Type::U64, Type::U64],
            Target::LINUX_AARCH64,
        )
        .required(),
        NativeCAggregateReturnMode::Indirect { size: 24, align: 8 }
    );
}

#[test]
fn protocol_constraints_resolve_in_their_lexical_container() {
    let source = r"
        Outer :: struct {
            Rule :: protocol { check :: proc() i32 }
            apply :: proc(T: @conforms(Rule)) void {}
        }
        Other :: struct {
            Rule :: protocol { check :: proc() bool }
        }
    ";
    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let rule = analyzed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Protocol(protocol) if protocol.methods[0].return_type == Type::I32 => {
                Some(protocol.decl_id)
            }
            _ => None,
        })
        .required();
    let apply = analyzed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "apply" => Some(proc),
            _ => None,
        })
        .required();
    assert_eq!(apply.params[0].constraints[0].protocol_decl_id, Some(rule));
}

#[test]
fn methods_use_all_protocol_constraints_and_report_ambiguity() {
    for (second_name, should_be_ambiguous) in [("second", false), ("first", true)] {
        let source = format!(
            r"
            First :: protocol {{ first :: proc(self: Self) i32 }}
            Second :: protocol {{ {second_name} :: proc(self: Self) i32 }}
            apply :: proc(T: @conforms(First, Second), value: T) i32 {{
                return value.{second_name}()
            }}
        "
        );
        let parsed = parse(&source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let analyzed = analyze(&parsed.module);
        let heads = analyzed
            .module
            .decls
            .iter()
            .map(DeclHead::from)
            .collect::<Vec<_>>();
        let head = heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Proc(proc) => Some(proc),
                _ => None,
            })
            .required();
        let syntax = parsed
            .module
            .items
            .iter()
            .find_map(|item| match item {
                ysa_syntax::ItemSyntax::Proc(proc) => Some(proc),
                _ => None,
            })
            .required();
        let body = analyze_proc_body(
            syntax,
            head,
            &collect_struct_table_from_heads(heads.iter()),
            &collect_decl_table(heads.iter(), analyzed.module.module_id),
            &heads,
            analyzed.module.module_id,
            &builtin_module_registry(),
        );
        if should_be_ambiguous {
            assert!(
                body.diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.span.is_some()
                        && diagnostic.message.contains("ambiguous")),
                "{:?}",
                body.diagnostics
            );
        } else {
            assert!(body.diagnostics.is_empty(), "{:?}", body.diagnostics);
        }
    }
}
