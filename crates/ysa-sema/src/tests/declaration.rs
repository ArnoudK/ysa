use super::helpers::*;
use crate::*;

#[test]
fn analyzes_proc_body_from_decl_head() {
    let source = r"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc (input: Pair,) {
                pair :: input
                pair.left = 1
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let struct_table = collect_struct_table_from_heads(heads.iter());
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let ysa_syntax::ItemSyntax::Proc(proc_syntax) = &parsed.module.items[1] else {
        panic!("expected proc syntax");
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
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains("use `pair : mut Type = value`")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn collects_opaque_handle_identity_and_rejects_construction() {
    let parsed = parse(
        r"
            Handle :: opaque

            main :: proc() Handle {
                return Handle.{}
            }
        ",
    );
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/handle.ysa".to_string().into()),
    );
    let Decl::Struct(handle) = &analyzed.module.decls[0] else {
        panic!("expected opaque aggregate declaration");
    };
    assert_eq!(handle.kind, AggregateKind::Opaque);
    assert!(handle.fields.is_empty());
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::OpaqueOperation { name, operation }
                if name == "Handle" && operation == "construction" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn permits_opaque_pointer_signatures_and_owner_module_casts() {
    let parsed = parse(
        r"
            Handle :: opaque

            cast :: proc(handle: ^Handle) ^u8 {
                return @ptrCast(^u8, handle)
            }
        ",
    );
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/handle.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_opaque_by_value_runtime_layouts() {
    let parsed = parse(
        r"
            Handle :: opaque

            Wrapper :: struct {
                handle: Handle,
            }

            pass :: proc(handle: Handle) Handle {
                return handle
            }
        ",
    );
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/handle.ysa".to_string().into()),
    );
    let operations = analyzed
        .diagnostics
        .iter()
        .filter_map(|diagnostic| match &diagnostic.kind {
            DiagnosticKind::OpaqueOperation { operation, .. } if diagnostic.span.is_some() => {
                Some(operation.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(operations.contains(&"use as a by-value aggregate field"));
    assert!(operations.contains(&"use as a by-value runtime parameter"));
    assert!(operations.contains(&"use as a by-value runtime return type"));
}
#[test]
fn resolves_value_receiver_methods_on_structs() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : i32,

                sum :: proc(self: Pair) i32 {
                    return self.left + self.right
                }
            }

            main :: proc() i32 {
                pair : Pair = Pair.{
                    left: 10,
                    right: 32,
                }
                return pair.sum()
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

    let Decl::Proc(main) = &analyzed.module.decls[2] else {
        panic!("expected main proc");
    };
    let Stmt::Return {
        value: Some(expr), ..
    } = &main.body.statements[1]
    else {
        panic!("expected return");
    };
    assert_eq!(expr.ty, Type::I32);
}
#[test]
fn resolves_imported_value_receiver_methods_on_structs() {
    let source = r#"
            std :: @import("std")

            main :: proc(io_value: std.io.Io) u8 {
                match io_value.cancel_requested() {
                    true => {
                        return 1
                    }
                    false => {
                        return 2
                    }
                }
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
}
#[test]
fn resolves_relative_imported_value_receiver_methods_on_structs() {
    let source = r#"
            io :: @import("./io.ysa")

            File :: struct {
                run :: proc(self: File, io_value: io.Io) u8 {
                    match io_value.cancel_requested() {
                        true => {
                            return 1
                        }
                        false => {
                            return 2
                        }
                    }
                }
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath(
            format!(
                "{}/std/file-test.ysa",
                env!("CARGO_MANIFEST_DIR")
                    .strip_suffix("/crates/ysa-sema")
                    .unwrap_or(env!("CARGO_MANIFEST_DIR"))
            )
            .into(),
        ),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn resolves_pointer_receiver_methods_on_structs() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : i32,

                swap :: proc(self: ^mut Pair) void {
                    temp :: self^.left
                    self^.left = self^.right
                    self^.right = temp
                }
            }

            main :: proc() i32 {
                pair : mut Pair = Pair.{
                    left: 10,
                    right: 32,
                }
                pair.swap()
                return pair.left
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
fn classifies_proc_parameter_modes_explicitly() {
    let source = r"
            Builder :: comptime proc(T: type, E: type, other: i32) type {
                return T
            }
        ";

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let DeclHead::Proc(proc) = &heads[0] else {
        panic!("expected proc head");
    };
    assert_eq!(proc.params.len(), 3);
    assert_eq!(proc.params[0].mode, ParamMode::Comptime);
    assert_eq!(proc.params[1].mode, ParamMode::Comptime);
    assert_eq!(proc.params[2].mode, ParamMode::Comptime);
    assert!(proc.comptime);
}
