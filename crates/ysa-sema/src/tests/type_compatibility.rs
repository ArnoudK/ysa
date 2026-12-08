use super::types_compatible_with_value;
use crate::tests::helpers::*;
use crate::*;

fn pointer(pointee: Type, mutable: bool) -> Type {
    Type::Pointer {
        pointee: Arc::new(pointee),
        mutable,
    }
}

fn callback(param: Type) -> Type {
    Type::Proc {
        params: Arc::from([ProcTypeParam {
            name: "value".into(),
            ty: param,
        }]),
        return_type: Arc::new(Type::Unit),
    }
}

#[test]
fn coercions_preserve_storage_layout_and_nested_mutability() {
    let error_union = Type::ErrorUnion {
        error: Arc::new(Type::Bool),
        payload: Arc::new(Type::I32),
    };
    assert!(types_compatible_with_value(&error_union, &Type::I32, None));
    assert!(!types_compatible_with_value(
        &pointer(error_union.clone(), false),
        &pointer(Type::I32, false),
        None
    ));
    assert!(!types_compatible_with_value(
        &Type::Option(Arc::new(error_union.clone())),
        &Type::Option(Arc::new(Type::I32)),
        None
    ));
    assert!(!types_compatible_with_value(
        &Type::Slice {
            element: Arc::new(error_union.clone()),
            zero_terminated: false,
            mutable: false
        },
        &Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: false
        },
        None,
    ));
    assert!(!types_compatible_with_value(
        &Type::FixedArray {
            element: Arc::new(error_union),
            len: 1
        },
        &Type::FixedArray {
            element: Arc::new(Type::I32),
            len: 1
        },
        Some(&Value::Array(vec![Value::Int(1)])),
    ));
    assert!(types_compatible_with_value(
        &pointer(Type::I32, false),
        &pointer(Type::I32, true),
        None
    ));
    assert!(!types_compatible_with_value(
        &pointer(pointer(Type::I32, false), true),
        &pointer(pointer(Type::I32, true), true),
        None
    ));
}

#[test]
fn procedure_parameters_are_contravariant_without_value_wrapping() {
    let readonly = callback(pointer(Type::I32, false));
    let mutable = callback(pointer(Type::I32, true));
    assert!(!types_compatible_with_value(&readonly, &mutable, None));
    assert!(types_compatible_with_value(&mutable, &readonly, None));
    let wrapped = callback(Type::ErrorUnion {
        error: Arc::new(Type::Bool),
        payload: Arc::new(Type::I32),
    });
    assert!(!types_compatible_with_value(
        &wrapped,
        &callback(Type::I32),
        None
    ));
    assert!(!types_compatible_with_value(
        &callback(Type::I32),
        &wrapped,
        None
    ));
}

#[test]
fn aggregate_identity_keeps_unresolved_and_generated_types_distinct() {
    let module = ModuleKey::SourcePath("types.ysa".into());
    let a = AggregateType {
        decl_id: DeclId(0),
        module_key: Some(module.clone()),
        generated_identity: None,
        name: "Foo".into(),
    };
    let mut b = a.clone();
    b.decl_id = DeclId(1);
    let unresolved = AggregateType::unresolved("Foo");
    assert_ne!(a, unresolved);
    assert_ne!(b, unresolved);
    assert_ne!(a, b);
    b.decl_id = a.decl_id;
    b.generated_identity = Some(CanonicalPath::new(module).child("Factory"));
    assert_ne!(a, b);
    let mut published = b.clone();
    published.decl_id = DeclId(99);
    published.module_key = Some(ModuleKey::SourcePath("consumer.ysa".into()));
    assert_eq!(b, published);
}

#[test]
fn source_checker_rejects_storage_and_callback_reinterpretation() {
    let parsed = parse(
        r"
        Failure :: error { failed }
        takes_pointer :: proc(value: ^Failure!i32) void {}
        mutate :: proc(value: ^mut i32) void { value^ = 7 }
        main :: proc(value: ^i32) void {
            takes_pointer(value)
            callback: proc(input: ^i32) void = mutate
            callback(value)
        }
    ",
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.span.is_some()
                && matches!(
                    diagnostic.kind,
                    DiagnosticKind::CallArgumentTypeMismatch { .. }
                        | DiagnosticKind::BindingTypeMismatch { .. }
                ))
            .count()
            >= 2,
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn compile_time_classification_is_shared_by_source_and_generated_heads() {
    let parsed = parse(
        r#"
        takes_link :: proc(link: Link, links: LinkSet, optional: ?type) void {}
        main :: proc() Link { return @systemLibrary("c") }
    "#,
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::TopLevelMainReturnNotRuntime { .. }
        ) && diagnostic.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
    let heads = collect_decl_heads(&parsed.module, &ModuleKey::SourcePath("params.ysa".into()));
    let DeclHead::Proc(head) = &heads[0] else {
        panic!("expected proc");
    };
    assert!(
        head.params
            .iter()
            .all(|param| param.mode == ParamMode::Comptime)
    );
    assert!(Type::Link.is_compile_time_only());
    assert!(Type::Option(Arc::new(Type::Type)).is_compile_time_only());
}

#[test]
fn generated_declarations_follow_all_protocol_method_ids() {
    let source = r"
        Make :: comptime proc() type { return struct { value: i32 } }
        use_type :: proc(value: Make()) void {}
        Last :: protocol {
            first :: proc() void
            second :: proc() void
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let declared = build_declared_module(
        &parsed.module,
        ModuleId(0),
        ModuleKey::SourcePath("ids.ysa".into()),
    );
    let max_method = declared
        .source_heads
        .iter()
        .filter_map(|head| match head {
            DeclHead::Protocol(protocol) => {
                protocol.methods.iter().map(|method| method.decl_id.0).max()
            }
            _ => None,
        })
        .max()
        .required();
    let requests = collect_registration_requests(&parsed.module, &declared, &test_module_roots());
    assert!(
        requests.diagnostics.is_empty(),
        "{:?}",
        requests.diagnostics
    );
    assert!(requests.requests.iter().any(|request| matches!(request, RegistrationRequest::Struct { head, .. } if head.decl_id.0 > max_method)));
}

#[test]
fn mismatch_display_qualifies_only_same_named_distinct_types() {
    let point = |module: &str, decl: u32| {
        Type::Aggregate(AggregateType {
            decl_id: DeclId(decl),
            module_key: Some(ModuleKey::SourcePath(module.into())),
            generated_identity: None,
            name: "Point".into(),
        })
    };
    let local = point("main.ysa", 1);
    let imported = point("geometry.ysa", 1);
    assert_eq!(
        Type::display_mismatch(&local, &imported),
        (
            "main.ysa::Point".to_string(),
            "geometry.ysa::Point".to_string()
        )
    );
    assert_eq!(
        Type::display_mismatch(
            &pointer(local.clone(), false),
            &pointer(imported.clone(), false)
        ),
        (
            "^main.ysa::Point".to_string(),
            "^geometry.ysa::Point".to_string()
        )
    );
    assert_eq!(
        Type::display_mismatch(&local, &Type::I32),
        ("Point".to_string(), "i32".to_string())
    );
}

#[test]
fn integer_constants_do_not_become_floats() {
    let source = r"
            WIDTH : f32 : 520
            take :: proc(value: f64) f64 {
                return value
            }
            main :: proc() void {
                _scaled :: take(7)
                _exact : f32 = 520.0
                _converted : f32 = @floatFromInt(f32, 520)
            }
        ";

    let analyzed = analyze(&parse(source).module);
    let guided = analyzed
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                &diagnostic.kind,
                DiagnosticKind::BindingTypeMismatch {
                    guidance: Some(TypeMismatchGuidance::FloatLiteral),
                    ..
                } | DiagnosticKind::CallArgumentTypeMismatch {
                    guidance: Some(TypeMismatchGuidance::FloatLiteral),
                    ..
                }
            ) && diagnostic.span.is_some()
        })
        .count();
    assert_eq!(guided, 2, "{:?}", analyzed.diagnostics);
    assert_eq!(analyzed.diagnostics.len(), 2, "{:?}", analyzed.diagnostics);
}

#[test]
fn integer_constants_outside_their_type_name_the_range() {
    let source = r"
            Pixel :: struct { level: u8 }
            take :: proc(value: i8) void {}
            main :: proc() u16 {
                _byte : u8 = 300
                _negative : u8 = -1
                take(128)
                _pixel := Pixel.{ level: 256 }
                _levels : [2]u8 = [1, 400]
                level : u8 = 1
                match level {
                    0..=999 => {}
                    _ => {}
                }
                return 70000
            }
        ";

    let analyzed = analyze(&parse(source).module);
    let messages = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.kind.render())
        .collect::<Vec<_>>();
    assert_eq!(
        messages,
        [
            "`300` does not fit in `u8`, whose values are 0 to 255",
            "`-1` does not fit in `u8`, whose values are 0 to 255",
            "`128` does not fit in `i8`, whose values are -128 to 127",
            "`256` does not fit in `u8`, whose values are 0 to 255",
            "`400` does not fit in `u8`, whose values are 0 to 255",
            "match pattern `999` does not fit in `u8`, whose values are 0 to 255",
            "`70000` does not fit in `u16`, whose values are 0 to 65535",
        ],
        "{:?}",
        analyzed.diagnostics
    );
}
