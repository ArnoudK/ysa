use super::helpers::*;
use crate::*;

#[test]
fn export_directive_resolves_a_local_runtime_procedure() {
    let source = r#"
        @export(.c, "ysa_add", add)
        add :: proc(left: i32, right: i32) i32 { return left + right }
    "#;
    let analyzed = analyze_with_module_key(
        &parse(source).module,
        ModuleKey::SourcePath("src/lib.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let [export] = analyzed.module.exports.as_slice() else {
        panic!("expected exactly one native export");
    };
    let Some(Decl::Proc(proc)) = analyzed.module.decls.first() else {
        panic!("expected exported procedure");
    };
    assert_eq!(export.symbol, "ysa_add");
    assert_eq!(export.decl_id, proc.decl_id);
    assert_eq!(export.canonical_path, proc.canonical_path);
    assert_eq!(
        &source[export.reference_span.start..export.reference_span.end],
        "add"
    );
}

#[test]
fn invalid_export_directives_have_located_diagnostics() {
    for source in [
        "@export(.c, \"bad-name\", helper) helper :: proc() void {}",
        "@export(.c, \"missing\", missing) helper :: proc() void {}",
        "@export(.c, \"constant\", value) value :: 1",
        "@export(.c, \"main\", main) main :: proc() i32 { return 0 }",
        "@export(.c, \"generic\", helper) helper :: proc(T: type) void {}",
    ] {
        let analyzed = analyze(&parse(source).module);
        assert!(
            analyzed.diagnostics.iter().any(|diagnostic| {
                matches!(
                    diagnostic.kind,
                    ysa_diagnostics::DiagnosticKind::InvalidExport { .. }
                ) && diagnostic.span.is_some()
            }),
            "expected a located export diagnostic for `{source}`: {:?}",
            analyzed.diagnostics
        );
    }
}

#[test]
fn duplicate_export_symbols_and_procedures_are_rejected() {
    let analyzed = analyze(
        &parse(
            r#"
                @export(.c, "same", first)
                @export(.c, "same", second)
                @export(.c, "third", first)
                first :: proc() void {}
                second :: proc() void {}
            "#,
        )
        .module,
    );
    let export_diagnostics = analyzed
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(
                diagnostic.kind,
                ysa_diagnostics::DiagnosticKind::InvalidExport { .. }
            )
        })
        .count();
    assert_eq!(export_diagnostics, 2, "{:?}", analyzed.diagnostics);
}

#[test]
fn extern_builtin_produces_typed_extern_proc_value() {
    let source = r#"
            abs :: @extern(.c, "abs", proc(value: i32) i32)

            main :: proc() i32 {
                return abs(-7)
            }
        "#;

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

    let Decl::Const(abs_decl) = &analyzed.module.decls[0] else {
        panic!("expected const");
    };
    assert!(matches!(
        abs_decl.value.const_value,
        Some(Value::ExternProc {
            abi: AbiKind::C,
            gc_mode: ExternGcMode::Safe,
            ref symbol,
            ty: Type::Proc { .. },
            ..
        }) if symbol == "abs"
    ));
}

#[test]
fn closure_builtin_requires_explicit_non_stack_environment_storage() {
    let accepted = analyze(
        &parse(
            r"
                Environment :: struct { offset: i32 }
                add :: proc(environment: ^mut Environment, value: i32) i32 {
                    return environment^.offset + value
                }
                main :: proc() i32 {
                    alloc :: @createAlloc(.c_alloc)
                    environment : mut ^mut Environment = alloc.create(Environment)
                    callback : proc(value: i32) i32 = @closure(add, environment)
                    return callback(1)
                }
            ",
        )
        .module,
    );
    assert!(
        accepted.diagnostics.is_empty(),
        "{:?}",
        accepted.diagnostics
    );

    let rejected = analyze(
        &parse(
            r"
                Environment :: struct { offset: i32 }
                add :: proc(environment: ^mut Environment, value: i32) i32 {
                    return environment^.offset + value
                }
                main :: proc() i32 {
                    environment : mut Environment = Environment.{ offset: 1 }
                    callback : proc(value: i32) i32 = @closure(add, ^environment)
                    return callback(1)
                }
            ",
        )
        .module,
    );
    assert!(
        rejected.diagnostics.iter().any(|diagnostic| {
            diagnostic.message.contains("non-stack environment pointer")
                && diagnostic.span.is_some()
        }),
        "{:?}",
        rejected.diagnostics
    );
}

#[test]
fn capturing_callable_c_callback_requires_userdata_and_trampoline() {
    let analyzed = analyze(
        &parse(
            r#"
                Environment :: struct { value: i32 }
                callback_code :: proc(environment: ^mut Environment, value: i32) i32 {
                    return environment^.value + value
                }
                register :: @extern(.c, "register_callback", proc(callback: proc(value: i32) i32) void, @callbackRetained("callback"))
                main :: proc() void {
                    alloc :: @createAlloc(.c_alloc)
                    environment : mut ^mut Environment = alloc.create(Environment)
                    register(@closure(callback_code, environment))
                }
            "#,
        )
        .module,
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| {
            diagnostic.message.contains("noncapturing procedure") && diagnostic.span.is_some()
        }),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn callback_lifetime_bindings_are_explicit_and_validate_userdata_storage() {
    let missing = analyze(
        &parse(r#"register :: @extern(.c, "register", proc(callback: proc(value: i32) i32) void)"#)
            .module,
    );
    assert!(missing.diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("exactly one `@callbackBorrowed`")
            && diagnostic.span.is_some()
    }));

    let retained_stack = analyze(
        &parse(
            r#"
                callback :: proc(userdata: ^mut u8) void {}
                register :: @extern(
                    .c,
                    "register",
                    proc(callback: proc(userdata: ^mut u8) void, userdata: ^mut u8) void,
                    @callbackRetained("callback", "userdata"),
                )
                main :: proc() void {
                    state : mut u8 = 0
                    register(callback, ^state)
                }
            "#,
        )
        .module,
    );
    assert!(retained_stack.diagnostics.iter().any(|diagnostic| {
        diagnostic.message.contains("retained C callback userdata")
            && diagnostic.message.contains("current stack frame")
            && diagnostic.span.is_some()
    }));

    let borrowed_stack = analyze(
        &parse(
            r#"
                callback :: proc(userdata: ^mut u8) void {}
                invoke :: @extern(
                    .c,
                    "invoke",
                    proc(callback: proc(userdata: ^mut u8) void, userdata: ^mut u8) void,
                    @callbackBorrowed("callback"),
                )
                main :: proc() void {
                    state : mut u8 = 0
                    invoke(callback, ^state)
                }
            "#,
        )
        .module,
    );
    assert!(
        borrowed_stack.diagnostics.is_empty(),
        "{:?}",
        borrowed_stack.diagnostics
    );
}

#[test]
fn c_variadic_calls_require_explicit_promotions() {
    let accepted = analyze(
        &parse(
            r#"
                printf :: @extern(.c, "printf", proc(format: ^u8, ..) i32)
                main :: proc() i32 {
                    return printf(@null(^u8), @cVarArg(7))
                }
            "#,
        )
        .module,
    );
    assert!(
        accepted.diagnostics.is_empty(),
        "{:?}",
        accepted.diagnostics
    );

    let rejected = analyze(
        &parse(
            r#"
                printf :: @extern(.c, "printf", proc(format: ^u8, ..) i32)
                main :: proc() i32 {
                    return printf(@null(^u8), 7)
                }
            "#,
        )
        .module,
    );
    assert!(
        rejected.diagnostics.iter().any(|diagnostic| {
            diagnostic
                .message
                .contains("every variadic argument wrapped in `@cVarArg(...)`")
                && diagnostic.span.is_some()
        }),
        "{:?}",
        rejected.diagnostics
    );
}
#[test]
fn extern_builtin_records_explicit_unsafe_gc_borrow() {
    let analyzed = analyze(
        &parse(r#"borrowed :: @extern(.c, "borrowed", proc(value: ^u8) void, .gc_unsafe)"#).module,
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Some(Decl::Const(decl)) = analyzed.module.decls.first() else {
        panic!("expected extern const declaration");
    };
    assert!(matches!(
        decl.value.const_value,
        Some(Value::ExternProc {
            gc_mode: ExternGcMode::UnsafeBorrow,
            ..
        })
    ));
}
#[test]
fn invalid_link_and_import_builtin_diagnostics_are_structured() {
    let source = r#"
            bad_extern_arity :: @extern(.c)
            bad_extern_abi :: @extern(1, "x", proc() void)
            bad_extern_symbol :: @extern(.c, 1, proc() void)
            bad_extern_type_arg :: @extern(.c, "x", i32)
            bad_target :: @target(1)
            bad_system_arg :: @systemLibrary(1)
            bad_js_arg :: @jsModule(1)
            bad_link_arg :: @linkSet(1)
            bad_import :: @import(1)
        "#;

    let analyzed = analyze(&parse(source).module);
    assert_invalid_extern_builtin_diagnostics(&analyzed.diagnostics);
    assert_invalid_link_import_builtin_diagnostics(&analyzed.diagnostics);
}
