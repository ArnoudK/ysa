use super::helpers::*;
use crate::*;

#[test]
fn typecheck_consumes_generated_heads_from_elaboration() {
    let source = r"
            main :: proc() i64 {
                return 1
            }
        ";

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(
        &parsed.module,
        standalone_source_module_id(),
        module_key.clone(),
    );
    let generated_container = Container {
        container_id: ContainerId(1),
        kind: ContainerKind::Struct,
        name: Some("Generated".to_string()),
        decl_id: Some(DeclId(1)),
        parent_container_id: Some(ContainerId(0)),
        canonical_path: CanonicalPath::new(module_key.clone()).child("Generated"),
        members: ContainerMembers::new(),
    };
    let provenance = Provenance {
        origin_module_key: module_key.clone(),
        origin_module_id: declared.module_id,
        origin_span: ysa_diagnostics::Span::new(0, 0),
        origin_decl_id: None,
        origin_container_id: Some(ContainerId(0)),
        instantiation_key: None,
    };
    let mut generated_interner = SymbolInterner::new();
    let elaborated = elaborate_declared_module_with_requests(
        &declared,
        vec![
            RegistrationRequest::Struct {
                head: StructDecl {
                    decl_id: DeclId(1),
                    container_id: generated_container.container_id,
                    parent_container_id: ContainerId(0),
                    canonical_path: generated_container.canonical_path.clone(),
                    generated_identity: None,
                    source_name: generated_interner
                        .name("Generated", ysa_diagnostics::Span::new(0, 0)),
                    name: "Generated".into(),
                    visibility: Visibility::Private,
                    kind: AggregateKind::Struct,
                    note: None,
                    fields: StructFields::new(),
                },
                container: generated_container.clone(),
                provenance: provenance.clone(),
            },
            RegistrationRequest::Proc {
                head: ProcHead {
                    decl_id: DeclId(2),
                    origin_decl_id: None,
                    container_id: ContainerId(0),
                    canonical_path: CanonicalPath::new(module_key.clone()).child("helper"),
                    source_name: generated_interner
                        .name("helper", ysa_diagnostics::Span::new(0, 0)),
                    name: "helper".into(),
                    visibility: Visibility::Private,
                    note: None,
                    comptime: false,
                    params: ProcParams::new(),
                    return_type: Type::I64,
                },
                syntax: None,
                provenance: provenance.clone(),
            },
        ],
    );

    let typed = typecheck_elaborated_module(
        &parsed.module,
        &elaborated.module,
        &builtin_module_registry(),
    );
    assert!(
        elaborated.diagnostics.is_empty(),
        "{:?}",
        elaborated.diagnostics
    );
    assert_eq!(elaborated.module.generated_decls.len(), 2);
    assert_eq!(elaborated.module.generated_containers.len(), 1);
    assert_eq!(typed.module.decls.len(), 3);
    assert_eq!(typed.module.containers.len(), 2);
    assert!(
        typed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == "Generated"))
    );
    assert!(
            typed.module
                .decls
                .iter()
                .any(|decl| matches!(decl, Decl::Proc(item) if item.name == "helper" && item.body.statements.is_empty()))
        );
}
#[test]
fn elaboration_rejects_conflicting_generated_structs() {
    let source = r"
            main :: proc() i64 {
                return 1
            }
        ";

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(
        &parsed.module,
        standalone_source_module_id(),
        module_key.clone(),
    );
    let generated_container = Container {
        container_id: ContainerId(1),
        kind: ContainerKind::Struct,
        name: Some("main".to_string()),
        decl_id: Some(DeclId(1)),
        parent_container_id: Some(ContainerId(0)),
        canonical_path: CanonicalPath::new(module_key.clone()).child("main"),
        members: ContainerMembers::new(),
    };
    let provenance = Provenance {
        origin_module_key: module_key,
        origin_module_id: declared.module_id,
        origin_span: ysa_diagnostics::Span::new(0, 0),
        origin_decl_id: None,
        origin_container_id: Some(ContainerId(0)),
        instantiation_key: None,
    };
    let mut generated_interner = SymbolInterner::new();

    let elaborated = elaborate_declared_module_with_requests(
        &declared,
        vec![RegistrationRequest::Struct {
            head: StructDecl {
                decl_id: DeclId(1),
                container_id: generated_container.container_id,
                parent_container_id: ContainerId(0),
                canonical_path: generated_container.canonical_path.clone(),
                generated_identity: None,
                source_name: generated_interner.name("main", ysa_diagnostics::Span::new(0, 0)),
                name: "main".into(),
                visibility: Visibility::Private,
                kind: AggregateKind::Struct,
                note: None,
                fields: StructFields::new(),
            },
            container: generated_container,
            provenance,
        }],
    );

    assert!(elaborated.diagnostics.iter().any(|diagnostic| matches!(
        &diagnostic.kind,
        DiagnosticKind::GeneratedDeclarationCanonicalPathConflict { path }
            if path == "src/generated.ysa::main" && diagnostic.span.is_some()
    )));
}
#[test]
fn elaboration_registers_specialization_as_generated_proc() {
    let source = r"
            identity :: proc(T: type, value: T) T {
                return value
            }
        ";
    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(
        &parsed.module,
        standalone_source_module_id(),
        module_key.clone(),
    );
    let DeclHead::Proc(source_head) = &declared.source_heads[0] else {
        panic!("expected proc head");
    };
    let source_syntax = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            ysa_syntax::ItemSyntax::Proc(proc) => Some(proc),
            _ => None,
        })
        .required_with("identity proc syntax");
    let request = specialization_registration_request(
        source_head,
        source_syntax,
        vec![("T".to_string(), Type::I32)],
        declared.module_id,
        DeclId(99),
        source_head.source_name.span,
    );
    let DeclHead::Proc(specialized_head) = (match &request {
        RegistrationRequest::Specialization { head, .. } => DeclHead::Proc(Arc::new(head.clone())),
        _ => panic!("expected specialization request"),
    }) else {
        panic!("expected proc head");
    };

    let elaborated = elaborate_declared_module_with_requests(&declared, vec![request]);

    assert!(
        elaborated.diagnostics.is_empty(),
        "{:?}",
        elaborated.diagnostics
    );
    assert!(
        elaborated.module.generated_decls.iter().any(
            |decl| matches!(&decl.head, DeclHead::Proc(proc)
                if proc.canonical_path == specialized_head.canonical_path
                    && proc.params.len() == 1
                    && proc.params[0].binding.ty == Type::I32
                    && proc.return_type == Type::I32)
        ),
        "{:?}",
        elaborated.module.generated_decls
    );
}
#[test]
fn elaboration_reuses_duplicate_specialization_request() {
    let source = r"
            identity :: proc(T: type, value: T) T {
                return value
            }
        ";
    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, standalone_source_module_id(), module_key);
    let DeclHead::Proc(source_head) = &declared.source_heads[0] else {
        panic!("expected proc head");
    };
    let source_syntax = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            ysa_syntax::ItemSyntax::Proc(proc) => Some(proc),
            _ => None,
        })
        .required_with("identity proc syntax");
    let request = specialization_registration_request(
        source_head,
        source_syntax,
        vec![("T".to_string(), Type::I32)],
        declared.module_id,
        DeclId(99),
        source_head.source_name.span,
    );

    let elaborated =
        elaborate_declared_module_with_requests(&declared, vec![request.clone(), request]);

    assert!(
        elaborated.diagnostics.is_empty(),
        "{:?}",
        elaborated.diagnostics
    );
    assert_eq!(elaborated.module.generated_decls.len(), 1);
}
#[test]
fn elaboration_rejects_unsubstituted_specialization_type_args() {
    let source = r"
            identity :: proc(T: type, value: T) T {
                return value
            }
        ";
    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, standalone_source_module_id(), module_key);
    let DeclHead::Proc(source_head) = &declared.source_heads[0] else {
        panic!("expected proc head");
    };
    let source_syntax = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            ysa_syntax::ItemSyntax::Proc(proc) => Some(proc),
            _ => None,
        })
        .required_with("identity proc syntax");
    let mut request = specialization_registration_request(
        source_head,
        source_syntax,
        vec![("T".to_string(), Type::I32)],
        declared.module_id,
        DeclId(99),
        source_head.source_name.span,
    );
    let RegistrationRequest::Specialization { head, .. } = &mut request else {
        panic!("expected specialization request");
    };
    head.return_type = aggregate("T");

    let elaborated = elaborate_declared_module_with_requests(&declared, vec![request]);

    assert!(elaborated.module.generated_decls.is_empty());
    assert!(
        elaborated.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::GeneratedSpecializationUnsubstitutedTypeParams
                if diagnostic.span.is_some()
        )),
        "{:?}",
        elaborated.diagnostics
    );
}
#[test]
fn specialization_instantiates_runtime_proc_head() {
    let span = ysa_diagnostics::Span::new(0, 0);
    let mut interner = SymbolInterner::new();
    let module_key = ModuleKey::SourcePath("src/generic.ysa".to_string().into());
    let path = CanonicalPath::new(module_key).child("box_value");
    let source_head = ProcHead {
        decl_id: DeclId(4),
        origin_decl_id: None,
        container_id: ContainerId(0),
        canonical_path: path.clone(),
        source_name: interner.name("box_value", span),
        name: "box_value".into(),
        visibility: Visibility::Private,
        note: None,
        comptime: false,
        params: vec![
            ProcParam {
                name: interner.name("T", span),
                binding: Binding {
                    name: "T".to_string(),
                    definition_span: span,
                    note: None,
                    ty: Type::Type,
                    reassignable: false,
                    mutable: false,
                },
                mode: ParamMode::Comptime,
                constraints: ProtocolConstraints::new(),
            },
            ProcParam {
                name: interner.name("value", span),
                binding: Binding {
                    name: "value".to_string(),
                    definition_span: span,
                    note: None,
                    ty: aggregate("T"),
                    reassignable: false,
                    mutable: false,
                },
                mode: ParamMode::Runtime,
                constraints: ProtocolConstraints::new(),
            },
        ]
        .into(),
        return_type: Type::Option(Arc::new(aggregate("T"))),
    };

    let instantiated = instantiate_proc_head_with_type_args(
        &source_head,
        path.with_instantiation("u64"),
        &[("T".to_string(), Type::U64)],
    );

    assert!(!instantiated.comptime);
    assert_eq!(instantiated.params.len(), 1);
    assert_eq!(instantiated.params[0].binding.name, "value");
    assert_eq!(instantiated.params[0].binding.ty, Type::U64);
    assert_eq!(instantiated.return_type, Type::Option(Arc::new(Type::U64)));
}

#[test]
fn generic_type_substitution_preserves_paths_members_and_literals() {
    let original = Type::Aggregate(AggregateType::unresolved(
        r#"source:"src/(T).ysa"::Make([]T, TypeAlias, Options.T, "T", Nested(T))"#,
    ));
    let substituted = substitute_type_args(&original, &[("T".into(), Type::I32)]);
    assert_eq!(
        substituted,
        Type::Aggregate(AggregateType::unresolved(
            r#"source:"src/(T).ysa"::Make([]i32, TypeAlias, Options.T, "T", Nested(i32))"#,
        )),
    );
}
#[test]
fn proc_body_records_runtime_generic_specialization_uses() {
    let source = r"
            identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                return identity(i32, 1)
            }
        ";

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generic.ysa".to_string().into());
    let heads = collect_decl_heads(&parsed.module, &module_key);
    let struct_table = collect_struct_table_from_heads(heads.iter());
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected main proc head");
    };
    let ysa_syntax::ItemSyntax::Proc(proc_syntax) = &parsed.module.items[1] else {
        panic!("expected main proc syntax");
    };
    let decl_table = collect_decl_table(&heads, standalone_source_module_id());
    let module_registry = builtin_module_registry();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &heads,
        module_registry.next_module_id(),
        &module_registry,
    );

    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    assert_eq!(analyzed.specialization_uses.len(), 1);
    let specialization_use = &analyzed.specialization_uses[0];
    assert_eq!(
        specialization_use.source,
        CanonicalPath::new(module_key).child("identity")
    );
    assert_eq!(
        specialization_use.instantiated,
        specialization_use.source.with_instantiation("i32")
    );
    assert_eq!(
        specialization_use.type_args,
        vec![("T".to_string(), Type::I32)]
    );
}
#[test]
fn type_functions_generate_structs_for_type_positions() {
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
    assert!(
        analyzed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::ArrayList(i32)"#))
    );
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    assert_eq!(main.params[0].mode, ParamMode::Runtime);
    assert!(
        matches!(main.params[0].binding.ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == r#"source:"src/generated.ysa"::ArrayList(i32)"#)
    );
}
#[test]
fn type_functions_can_return_locally_bound_struct_types() {
    let source = r"
            ArrayList :: comptime proc(T: type) type {
                List :: struct {
                    items: []T,
                    len: u64,
                }
                return List
            }

            main :: proc(list: ArrayList(i32)) u64 {
                return list.len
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
    assert!(
        analyzed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::ArrayList(i32)"#))
    );
}
#[test]
fn type_functions_can_chain_nested_type_function_calls() {
    let source = r"
            Pair :: comptime proc(T: type) type {
                return struct {
                    left: T,
                    right: T,
                }
            }

            ArrayList :: comptime proc(T: type) type {
                Inner :: Pair(T)
                return struct {
                    items: []Inner,
                    len: u64,
                }
            }

            main :: proc(list: ArrayList(i32)) u64 {
                return list.len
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
    assert!(
        analyzed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::Pair(i32)"#))
    );
    let Decl::Struct(array_list) = analyzed
        .module
        .decls
        .iter()
        .find(|decl| matches!(decl, Decl::Struct(item) if item.name == r#"source:"src/generated.ysa"::ArrayList(i32)"#))
        .required_with("generated ArrayList(i32) struct")
    else {
        unreachable!();
    };
    assert!(matches!(
        array_list.fields[0].ty,
        Type::Slice { ref element, .. } if matches!(element.as_ref(), Type::Aggregate(aggregate) if aggregate.name.as_ref() == r#"source:"src/generated.ysa"::Pair(i32)"#)
    ));
}
