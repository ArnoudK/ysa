use super::helpers::*;
use crate::*;

#[test]
fn accepts_relative_dot_ysa_imports() {
    let source = r#"
            main :: proc() {
                local :: @import("./math.ysa")
            }
        "#;

    let math_parsed = parse("");
    let math_declared = build_declared_module(
        &math_parsed.module,
        standalone_source_module_id(),
        ModuleKey::SourcePath("src/math.ysa".to_string().into()),
    );
    let math_elaborated =
        elaborate_declared_module_with_requests(&math_declared, std::iter::empty());
    let math_typed = typecheck_elaborated_module(
        &math_parsed.module,
        &math_elaborated.module,
        &builtin_module_registry(),
    );
    let mut module_registry = builtin_module_registry();
    module_registry.insert(source_module_info(&math_typed.module));

    let parsed = parse(source);
    let declared = build_declared_module(
        &parsed.module,
        module_registry.next_module_id(),
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let collected = collect_registration_requests(&parsed.module, &declared, &test_module_roots());
    let elaborated = elaborate_declared_module_with_requests(&declared, collected.requests);
    let analyzed =
        typecheck_elaborated_module(&parsed.module, &elaborated.module, &module_registry);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(proc) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &proc.body.statements[0] else {
        panic!("expected import binding");
    };
    assert_eq!(
        value.ty,
        Type::Module(CanonicalPath::new(ModuleKey::SourcePath(
            "src/math.ysa".to_string().into()
        )))
    );
}

#[test]
fn rejects_opaque_pointer_casts_outside_the_defining_module() {
    let api_parsed = parse("pub Handle :: opaque\n");
    let api_declared = build_declared_module(
        &api_parsed.module,
        standalone_source_module_id(),
        ModuleKey::SourcePath("src/api.ysa".to_string().into()),
    );
    let api_elaborated = elaborate_declared_module_with_requests(&api_declared, std::iter::empty());
    let api_typed = typecheck_elaborated_module(
        &api_parsed.module,
        &api_elaborated.module,
        &builtin_module_registry(),
    );
    let mut registry = builtin_module_registry();
    registry.insert(source_module_info(&api_typed.module));

    let parsed = parse(
        r#"
            api :: @import("./api.ysa")

            main :: proc() ^u8 {
                return @ptrCast(^u8, @null(^api.Handle))
            }
        "#,
    );
    let declared = build_declared_module(
        &parsed.module,
        registry.next_module_id(),
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let collected = collect_registration_requests(&parsed.module, &declared, &test_module_roots());
    let elaborated = elaborate_declared_module_with_requests(&declared, collected.requests);
    let analyzed = typecheck_elaborated_module(&parsed.module, &elaborated.module, &registry);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OpaqueOperation { operation, .. }
                if operation == "pointer casts outside its defining module"
                    && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn reports_unknown_named_package_imports() {
    let source = r#"
            main :: proc() {
                local :: @import("math")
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
            DiagnosticKind::UnknownPackage { name }
                if name == "math" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
