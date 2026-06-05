use std::sync::Arc;

use ysa_syntax::parse;

use super::{
    AbiKind, AllocatorKind, CanonicalPath, Container, ContainerId, ContainerKind, Decl, DeclHead,
    DeclId, ForSource, MatchPattern, ModuleKey, NativeCAbiRegisterKind, NativeCAggregatePassMode,
    ParamMode, ProcHead, ProcParam, ProcParams, ProtocolConstraints, Provenance,
    RegistrationRequest, Stmt, Type, Value, analyze, analyze_proc_body, analyze_with_module_key,
    build_declared_module, builtin_module_registry, classify_native_c_aggregate_fields_pass_mode,
    collect_decl_heads, collect_decl_table, collect_registration_requests, collect_struct_table,
    collect_type_references, default_target_layout, elaborate_declared_module_with_requests,
    instantiate_proc_head_with_type_args, layout_of_type, specialization_registration_request,
    standard_library_source_path, typecheck_elaborated_module, validate_struct_layouts_from_heads,
};
use crate::Binding;
use ysa_target::Target;

fn aggregate(name: &str) -> Type {
    Type::Aggregate(super::AggregateType::unresolved(name.to_string()))
}

#[test]
fn marks_mutable_parameters_and_const_values() {
    let source = r#"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc (input: mut Vec2,) i64 {
                value :: 1
                return value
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
    match &analyzed.module.decls[1] {
        Decl::Proc(proc) => {
            assert!(proc.params[0].binding.mutable);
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
            Decl::Struct(item) => item.canonical_path.mangle(),
            _ => unreachable!(),
        },
        "src/main.ysa::Vec2"
    );
    assert_eq!(analyzed.module.containers[0].kind, ContainerKind::Module);
    assert_eq!(analyzed.module.containers[1].kind, ContainerKind::Struct);
}

#[test]
fn resolves_this_inside_struct_containers_only() {
    let source = r#"
            Vec2 :: struct {
                size_of_self :: proc() type {
                    return @This()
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
    assert_eq!(expr.const_value, Some(Value::Type(aggregate("Vec2"))));
}

#[test]
fn resolves_this_inside_module_containers() {
    let source = r#"
            main :: proc() {
                self_ty :: @This()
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
            ref symbol,
            ty: Type::Proc { .. },
        }) if symbol == "abs"
    ));
}

#[test]
fn target_and_link_builtins_typecheck_inside_comptime_proc_matches() {
    let source = r#"
            select_link :: comptime proc() Link {
                match @target().kind {
                    .native => {
                        return @systemLibrary("m")
                    }
                    .javascript => {
                        return @jsModule("fs")
                    }
                }
            }

            main :: proc() i32 {
                return 0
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

    let Decl::Proc(proc) = &analyzed.module.decls[0] else {
        panic!("expected comptime proc");
    };
    assert!(proc.comptime);
    assert_eq!(proc.return_type, Type::Link);

    let Stmt::Match { value, arms, .. } = &proc.body.statements[0] else {
        panic!("expected match statement");
    };
    assert_eq!(value.ty, Type::TargetKind);
    assert_eq!(arms.len(), 2);

    let Stmt::Return {
        value: Some(native_expr),
        ..
    } = &arms[0].block.statements[0]
    else {
        panic!("expected native return");
    };
    assert_eq!(native_expr.ty, Type::Link);

    let Stmt::Return {
        value: Some(js_expr),
        ..
    } = &arms[1].block.statements[0]
    else {
        panic!("expected javascript return");
    };
    assert_eq!(js_expr.ty, Type::Link);
}

#[test]
fn resolves_container_const_values() {
    let source = r#"
            Bar :: struct {
                Foo :: 42
            }

            main :: proc() i32 {
                return Bar.Foo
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
    let parsed = parse(
        r#"
        Writer :: protocol {
            write :: proc(bytes: []u8) u64
            flush :: proc() void
        }

        copy :: proc(T: @conforms(Writer)) void {
        }
        "#,
    );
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
        proc.params[0].constraints[0].protocol_decl_id,
        Some(protocol.decl_id)
    );
}

#[test]
fn resolves_top_level_this_alias() {
    let source = r#"
            Name :: @This()

            get_name :: proc() type {
                return Name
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
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("expression statements must be runtime-lowerable")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_top_level_struct_named_main() {
    let source = r#"
            main :: struct {
                value : i32,
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains("reserved for the program entry proc")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_multiple_top_level_main_procs() {
    let source = r#"
            main :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                return 2
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed
            .diagnostics
            .iter()
            .filter(|diag| diag.message.contains("unique program entry proc"))
            .count()
            >= 2,
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_comptime_top_level_main_proc() {
    let source = r#"
            main :: comptime proc() type {
                return struct {
                    value : i32,
                }
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("top-level `main` cannot be a comptime proc")),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains("must return a runtime value")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn analyzes_proc_body_from_decl_head() {
    let source = r#"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc (input: Pair,) {
                pair :: input
                pair.left = 1
            }
        "#;

    let parsed = parse(source);
    let struct_table = collect_struct_table(&parsed.module);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let proc_syntax = match &parsed.module.items[1] {
        ysa_syntax::ItemSyntax::Proc(proc) => proc,
        _ => panic!("expected proc syntax"),
    };
    let decl_table = collect_decl_table(&heads);
    let module_registry = builtin_module_registry();
    let head_refs = heads.iter().collect::<Vec<_>>();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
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
fn allows_field_assignment_through_mutable_struct_root() {
    let source = r#"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc () {
                pair : mut Pair = Pair.{
                    left: 1,
                    right: 2,
                }
                pair.left = 3
            }
        "#;

    let parsed = parse(source);
    let struct_table = collect_struct_table(&parsed.module);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let proc_syntax = match &parsed.module.items[1] {
        ysa_syntax::ItemSyntax::Proc(proc) => proc,
        _ => panic!("expected proc syntax"),
    };
    let decl_table = collect_decl_table(&heads);
    let module_registry = builtin_module_registry();
    let head_refs = heads.iter().collect::<Vec<_>>();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn non_reassignable_bindings_suggest_reassignable_binding_syntax() {
    let source = r#"
            main :: proc () i32 {
                value : i32 : 1
                value = 7
                return value
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| {
            diag.span.is_some() && diag.message.contains("declare it with `:=` or `: Type =`")
        }),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn reassignable_typed_bindings_do_not_allow_field_assignment() {
    let source = r#"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc () {
                pair : Pair = Pair.{
                    left: 1,
                    right: 2,
                }
                pair.left = 3
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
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
fn reassignable_typed_bindings_allow_root_assignment() {
    let source = r#"
            main :: proc () i32 {
                value : i32 = 1
                value = 7
                return value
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
fn rejects_field_assignment_through_immutable_pointer_to_struct() {
    let source = r#"
            Pair :: struct {
                left : i64,
                right : i64,
            }

            main :: proc () {
                pair : mut Pair = Pair.{
                    left: 1,
                    right: 2,
                }
                ptr : ^Pair : ^pair
                ptr^.left = 3
            }
        "#;

    let parsed = parse(source);
    let struct_table = collect_struct_table(&parsed.module);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let proc_syntax = match &parsed.module.items[1] {
        ysa_syntax::ItemSyntax::Proc(proc) => proc,
        _ => panic!("expected proc syntax"),
    };
    let decl_table = collect_decl_table(&heads);
    let module_registry = builtin_module_registry();
    let head_refs = heads.iter().collect::<Vec<_>>();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("use a `mut` pointer, slice, or unknown-length array view")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_assignment_to_tag_variant_field_projection() {
    let source = r#"
            Answer :: tag {
                empty : void,
                int : i32,
            }

            main :: proc () {
                answer : Answer = Answer.int{1}
                answer.int = 2
            }
        "#;

    let parsed = parse(source);
    let struct_table = collect_struct_table(&parsed.module);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/test.ysa".to_string().into()),
    );
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected proc head");
    };
    let proc_syntax = match &parsed.module.items[1] {
        ysa_syntax::ItemSyntax::Proc(proc) => proc,
        _ => panic!("expected proc syntax"),
    };
    let decl_table = collect_decl_table(&heads);
    let module_registry = builtin_module_registry();
    let head_refs = heads.iter().collect::<Vec<_>>();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
        &module_registry,
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("tag `Answer` has no value field `int`")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn collects_type_references_to_struct_containers() {
    let source = r#"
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
        "#;

    let parsed = parse(source);
    let struct_table = collect_struct_table(&parsed.module);
    let refs = collect_type_references(&parsed.module, &struct_table);
    assert_eq!(refs.len(), 3);
    assert!(refs.iter().all(|reference| reference.name == "Vec2"));
    assert!(
        refs.iter()
            .all(|reference| reference.definition_span.start
                == source.find("Vec2 :: struct").unwrap())
    );
}

#[test]
fn builds_canonical_paths_for_nested_items_and_instantiations() {
    let source = r#"
            Vec2 :: struct {
                zero :: proc() i64 {
                    return 0
                }
            }
        "#;

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/math.ysa".to_string().into()),
    );
    let DeclHead::Struct(struct_head) = &heads[0] else {
        panic!("expected struct");
    };
    let DeclHead::Proc(proc_head) = &heads[1] else {
        panic!("expected nested proc");
    };

    assert_eq!(struct_head.canonical_path.mangle(), "src/math.ysa::Vec2");
    assert_eq!(
        proc_head.canonical_path.mangle(),
        "src/math.ysa::Vec2::zero"
    );
    assert_eq!(
        proc_head.canonical_path.with_instantiation("a1b2").mangle(),
        "src/math.ysa::Vec2::zero::a1b2"
    );
}

#[test]
fn resolves_nested_container_members_lexically() {
    let source = r#"
            Outer :: struct {
                Inner :: struct {
                    value : i32,
                }

                make :: proc() i32 {
                    item : Inner = Inner.{
                        value: 7,
                    }
                    return item.value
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

    let Decl::Proc(proc) = &analyzed.module.decls[2] else {
        panic!("expected nested proc");
    };
    let Stmt::Bind { binding, value, .. } = &proc.body.statements[0] else {
        panic!("expected nested bind");
    };
    assert_eq!(binding.ty.display(), "Inner");
    assert_eq!(value.ty.display(), "Inner");
}

#[test]
fn resolves_value_receiver_methods_on_structs() {
    let source = r#"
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
    let source = r#"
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
fn resolves_builtin_imports_to_canonical_module_paths() {
    let source = r#"
            main :: proc() {
                std :: @import("std")
                debug :: std.debug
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
    let Decl::Proc(proc) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &proc.body.statements[0] else {
        panic!("expected import binding");
    };
    assert_eq!(
        value.ty,
        Type::Module(CanonicalPath::new(ModuleKey::SourcePath(
            standard_library_source_path().into()
        )))
    );
}

#[test]
fn resolves_allocator_builtins() {
    let source = r#"
            main :: proc() {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                single :: alloc.create(i32)
                many :: alloc.alloc(i32, 4)
                head :: many.ptr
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

    let Decl::Proc(proc) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &proc.body.statements[1] else {
        panic!("expected allocator binding");
    };
    assert_eq!(value.ty, Type::Gc);
    let Stmt::Bind { value, .. } = &proc.body.statements[2] else {
        panic!("expected allocator binding");
    };
    assert_eq!(value.ty, Type::Allocator);
    let Stmt::Bind { value, .. } = &proc.body.statements[3] else {
        panic!("expected single allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Pointer {
            pointee: Arc::new(Type::I32),
            mutable: true,
            gc_managed: true,
            allocator: Some(AllocatorKind::Gc),
        }
    );
    let Stmt::Bind { value, .. } = &proc.body.statements[4] else {
        panic!("expected slice allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: true,
            gc_managed: true,
            allocator: Some(AllocatorKind::Gc),
        }
    );
}

#[test]
fn resolves_allocator_methods_on_allocator_values() {
    let source = r#"
            std :: @import("std")

            main :: proc() {
                c_alloc :: std.mem.c_allocator
                single :: c_alloc.create(i32)
                many :: c_alloc.alloc(i32, 4)
                head :: many.ptr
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

    let Decl::Proc(proc) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &proc.body.statements[1] else {
        panic!("expected single allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Pointer {
            pointee: Arc::new(Type::I32),
            mutable: true,
            gc_managed: false,
            allocator: Some(AllocatorKind::C),
        }
    );
    let Stmt::Bind { value, .. } = &proc.body.statements[2] else {
        panic!("expected slice allocation binding");
    };
    assert_eq!(
        value.ty,
        Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: true,
            gc_managed: false,
            allocator: Some(AllocatorKind::C),
        }
    );
}

#[test]
fn create_alloc_makes_allocator_handles_explicit() {
    let source = r#"
            main :: proc() {
                alloc :: @createAlloc(.c_alloc)
                items :: alloc.alloc(i32, 4)
                alloc.free(items)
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
fn rejects_free_when_allocator_value_does_not_match_allocated_value() {
    let source = r#"
            std :: @import("std")

            main :: proc() i32 {
                gc :: @createGC()
                managed :: gc.allocator().alloc(i32, 1)
                std.mem.c_allocator.free(managed)
                return 0
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("does not match value allocated with `GC allocator`")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn accepts_unknown_length_array_types() {
    let source = r#"
            main :: proc(bytes: [*:0](.c_alloc)u8) void {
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

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    assert!(matches!(
        main.params[0].binding.ty,
        Type::UnknownArray {
            zero_terminated: true,
            allocator: Some(AllocatorKind::C),
            ..
        }
    ));
}

#[test]
fn accepts_free_for_c_alloc_values() {
    let source = r#"
            main :: proc() {
                alloc :: @createAlloc(.c_alloc)
                single :: alloc.create(i32)
                items :: alloc.alloc(i32, 4)
                alloc.free(single)
                alloc.free(items)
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
fn accepts_realloc_for_c_and_gc_slices() {
    let source = r#"
            main :: proc() {
                @withGC()
                gc :: @createGC()
                alloc :: @createAlloc(.c_alloc)
                raw := alloc.alloc(i32, 2)
                managed_alloc :: gc.allocator()
                managed := managed_alloc.alloc(i32, 2)
                raw = alloc.realloc(raw, 4)
                managed = managed_alloc.realloc(managed, 4)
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
fn rejects_realloc_for_arena_slices() {
    let source = r#"
            main :: proc() {
                alloc :: @createAlloc(.arena_alloc)
                items := alloc.alloc(i32, 2)
                items = alloc.realloc(items, 4)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let messages: Vec<&str> = analyzed
        .diagnostics
        .iter()
        .map(|diag| diag.message.as_str())
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("allocator.realloc does not support `.arena_alloc`")),
        "{messages:?}"
    );
}

#[test]
fn rejects_stack_allocator_in_struct_fields_and_proc_signatures() {
    let source = r#"
            Holder :: struct {
                items: [](.stack)i32,
            }

            take :: proc(items: [](.stack)i32) void {
            }

            give :: proc() [](.stack)i32 {
                alloc :: @createAlloc(.stack)
                items := alloc.alloc(i32, 2)
                return items
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let messages: Vec<&str> = analyzed
        .diagnostics
        .iter()
        .map(|diag| diag.message.as_str())
        .collect();
    assert_eq!(
        messages,
        vec![
            "struct fields cannot use `.stack`-allocated reference types because they may escape the current frame",
            "procedure parameters cannot use `.stack`-allocated reference types",
        ]
    );
}

#[test]
fn rejects_free_for_non_c_alloc_values() {
    let source = r#"
            main :: proc() {
                @withGC()
                gc :: @createGC()
                c_alloc :: @createAlloc(.c_alloc)
                arena_alloc :: @createAlloc(.arena_alloc)
                raw :: c_alloc.create(i32)
                arena :: arena_alloc.create(i32)
                managed :: gc.allocator().create(i32)
                arena_alloc.free(raw)
                gc.allocator().free(managed)
                c_alloc.free(arena)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let messages: Vec<&str> = analyzed
        .diagnostics
        .iter()
        .map(|diag| diag.message.as_str())
        .collect();

    assert!(
        messages
            .iter()
            .any(|message| message.contains("allocator.free only supports `.c_alloc`")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|message| message.contains(
            "allocator.free with `.c_alloc` does not match value allocated with `.arena_alloc`"
        )),
        "{messages:?}"
    );
}

#[test]
fn accepts_relative_dot_ysa_imports() {
    let source = r#"
            main :: proc() {
                local :: @import("./math.ysa")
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
fn rejects_non_builtin_imports_without_dot_and_ysa() {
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
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("must start with `.` and end with `.ysa`")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn resolves_slice_pointer_and_string_types() {
    let source = r#"
            main :: proc(
                bytes: []u8,
                ptr: ^i32,
                name: string,
            ) u64 {
                length : u64 : bytes.len
                head : [*]u8 : bytes.ptr
                name_len : u64 : name.len
                name_ptr : [*]u8 : name.ptr
                return length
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
fn coerces_negative_const_ints_without_truncation() {
    let source = r#"
            main :: proc() i32 {
                value : i32 : -12
                return value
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
fn typechecks_checked_wrapping_and_bitwise_binary_ops() {
    let source = r#"
            main :: proc() i32 {
                value : i32 : 1 + 2 * 3
                wrap : i32 : value +% 1
                mask : i32 : wrap bAnd 7
                return mask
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
fn typechecks_explicit_float_operators() {
    let source = r#"
            main :: proc() bool {
                value : f64 = 1.5 +. 2.5 *. 2.0
                return value ==. 6.5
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
fn rejects_plain_float_operators() {
    let source = r#"
            main :: proc() bool {
                value : f32 = 1.0 + 2.0
                return value == 3.0
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("use dot-suffixed operators for floats")),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("use dot-suffixed comparisons")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_float_operators_for_integers() {
    let source = r#"
            main :: proc() bool {
                value : i32 : 1 +. 2
                return value ==. 3
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("float operators require floating-point operands")),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("float comparison operators require floating-point operands")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn typecheck_consumes_generated_heads_from_elaboration() {
    let source = r#"
            main :: proc() i64 {
                return 1
            }
        "#;

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, module_key.clone());
    let generated_container = Container {
        container_id: ContainerId(1),
        kind: ContainerKind::Struct,
        name: Some("Generated".to_string()),
        decl_id: Some(super::DeclId(1)),
        parent_container_id: Some(ContainerId(0)),
        canonical_path: CanonicalPath::new(module_key.clone()).child("Generated"),
        members: super::ContainerMembers::new(),
    };
    let provenance = Provenance {
        origin_module_key: module_key.clone(),
        origin_span: ysa_diagnostics::Span::new(0, 0),
        origin_decl_id: None,
        origin_container_id: Some(ContainerId(0)),
        instantiation_key: None,
    };
    let elaborated = elaborate_declared_module_with_requests(
        &declared,
        vec![
            RegistrationRequest::Struct {
                head: super::StructDecl {
                    decl_id: super::DeclId(1),
                    container_id: generated_container.container_id,
                    parent_container_id: ContainerId(0),
                    canonical_path: generated_container.canonical_path.clone(),
                    name: "Generated".to_string(),
                    kind: super::AggregateKind::Struct,
                    definition_span: ysa_diagnostics::Span::new(0, 0),
                    note: None,
                    fields: super::StructFields::new(),
                },
                container: generated_container.clone(),
                provenance: provenance.clone(),
            },
            RegistrationRequest::Proc {
                head: ProcHead {
                    decl_id: super::DeclId(2),
                    container_id: ContainerId(0),
                    canonical_path: CanonicalPath::new(module_key.clone()).child("helper"),
                    name: "helper".to_string(),
                    definition_span: ysa_diagnostics::Span::new(0, 0),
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
    let source = r#"
            main :: proc() i64 {
                return 1
            }
        "#;

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, module_key.clone());
    let generated_container = Container {
        container_id: ContainerId(1),
        kind: ContainerKind::Struct,
        name: Some("main".to_string()),
        decl_id: Some(super::DeclId(1)),
        parent_container_id: Some(ContainerId(0)),
        canonical_path: CanonicalPath::new(module_key.clone()).child("main"),
        members: super::ContainerMembers::new(),
    };
    let provenance = Provenance {
        origin_module_key: module_key,
        origin_span: ysa_diagnostics::Span::new(0, 0),
        origin_decl_id: None,
        origin_container_id: Some(ContainerId(0)),
        instantiation_key: None,
    };

    let elaborated = elaborate_declared_module_with_requests(
        &declared,
        vec![RegistrationRequest::Struct {
            head: super::StructDecl {
                decl_id: super::DeclId(1),
                container_id: generated_container.container_id,
                parent_container_id: ContainerId(0),
                canonical_path: generated_container.canonical_path.clone(),
                name: "main".to_string(),
                kind: super::AggregateKind::Struct,
                definition_span: ysa_diagnostics::Span::new(0, 0),
                note: None,
                fields: super::StructFields::new(),
            },
            container: generated_container,
            provenance,
        }],
    );

    assert!(elaborated.diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("conflicts with an existing canonical path")
    }));
}

#[test]
fn elaboration_registers_specialization_as_generated_proc() {
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }
        "#;
    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, module_key.clone());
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
        .expect("identity proc syntax");
    let request = specialization_registration_request(
        source_head,
        source_syntax,
        vec![("T".to_string(), Type::I32)],
        DeclId(99),
        source_head.definition_span,
    );
    let DeclHead::Proc(specialized_head) = (match &request {
        RegistrationRequest::Specialization { head, .. } => DeclHead::Proc(head.clone()),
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
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }
        "#;
    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, module_key);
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
        .expect("identity proc syntax");
    let request = specialization_registration_request(
        source_head,
        source_syntax,
        vec![("T".to_string(), Type::I32)],
        DeclId(99),
        source_head.definition_span,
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
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }
        "#;
    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, module_key);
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
        .expect("identity proc syntax");
    let mut request = specialization_registration_request(
        source_head,
        source_syntax,
        vec![("T".to_string(), Type::I32)],
        DeclId(99),
        source_head.definition_span,
    );
    let RegistrationRequest::Specialization { head, .. } = &mut request else {
        panic!("expected specialization request");
    };
    head.return_type = aggregate("T");

    let elaborated = elaborate_declared_module_with_requests(&declared, vec![request]);

    assert!(elaborated.module.generated_decls.is_empty());
    assert!(
        elaborated
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("unsubstituted generic")),
        "{:?}",
        elaborated.diagnostics
    );
}

#[test]
fn specialization_instantiates_runtime_proc_head() {
    let span = ysa_diagnostics::Span::new(0, 0);
    let module_key = ModuleKey::SourcePath("src/generic.ysa".to_string().into());
    let path = CanonicalPath::new(module_key).child("box_value");
    let source_head = ProcHead {
        decl_id: DeclId(4),
        container_id: ContainerId(0),
        canonical_path: path.clone(),
        name: "box_value".to_string(),
        definition_span: span,
        note: None,
        comptime: false,
        params: vec![
            ProcParam {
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
fn proc_body_records_runtime_generic_specialization_uses() {
    let source = r#"
            identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                return identity(i32, 1)
            }
        "#;

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generic.ysa".to_string().into());
    let struct_table = collect_struct_table(&parsed.module);
    let heads = collect_decl_heads(&parsed.module, &module_key);
    let DeclHead::Proc(head) = &heads[1] else {
        panic!("expected main proc head");
    };
    let proc_syntax = match &parsed.module.items[1] {
        ysa_syntax::ItemSyntax::Proc(proc) => proc,
        _ => panic!("expected main proc syntax"),
    };
    let decl_table = collect_decl_table(&heads);
    let module_registry = builtin_module_registry();
    let head_refs = heads.iter().collect::<Vec<_>>();
    let analyzed = analyze_proc_body(
        proc_syntax,
        head,
        &struct_table,
        &decl_table,
        &head_refs,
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
fn comptime_type_calls_feed_elaboration_without_hidden_runtime_filtering() {
    let source = r#"
            Make :: comptime proc(T: type) type {
                return struct {
                    value: T,
                }
            }

            main :: proc() i64 {
                item : Make(i32) : Make(i32).{
                    value: 1,
                }
                return 1
            }
        "#;

    let parsed = parse(source);
    let module_key = ModuleKey::SourcePath("src/generated.ysa".to_string().into());
    let declared = build_declared_module(&parsed.module, module_key.clone());
    let collected = collect_registration_requests(&parsed.module, &declared);
    assert!(
        collected.diagnostics.is_empty(),
        "{:?}",
        collected.diagnostics
    );
    assert_eq!(collected.requests.len(), 1);

    let analyzed = analyze_with_module_key(&parsed.module, module_key);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    assert_eq!(analyzed.module.decls.len(), 3);

    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected main proc");
    };
    assert_eq!(main.body.statements.len(), 2);
    assert!(
        analyzed
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == "Make(i32)"))
    );
}

#[test]
fn type_functions_generate_structs_for_type_positions() {
    let source = r#"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    items: []T,
                    len: u64,
                }
            }

            main :: proc(list: ArrayList(i32)) u64 {
                return list.len
            }
        "#;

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
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == "ArrayList(i32)"))
    );
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    assert_eq!(main.params[0].mode, ParamMode::Runtime);
    assert!(
        matches!(main.params[0].binding.ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == "ArrayList(i32)")
    );
}

#[test]
fn classifies_proc_parameter_modes_explicitly() {
    let source = r#"
            Builder :: comptime proc(T: type, E: type, other: i32) type {
                return T
            }
        "#;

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

#[test]
fn type_functions_can_return_locally_bound_struct_types() {
    let source = r#"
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
        "#;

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
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == "ArrayList(i32)"))
    );
}

#[test]
fn type_functions_can_chain_nested_type_function_calls() {
    let source = r#"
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
        "#;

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
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == "Pair(i32)"))
    );
    let Decl::Struct(array_list) = analyzed
        .module
        .decls
        .iter()
        .find(|decl| matches!(decl, Decl::Struct(item) if item.name == "ArrayList(i32)"))
        .expect("generated ArrayList(i32) struct")
    else {
        unreachable!();
    };
    assert!(matches!(
        array_list.fields[0].ty,
        Type::Slice { ref element, .. } if matches!(element.as_ref(), Type::Aggregate(aggregate) if aggregate.name.as_ref() == "Pair(i32)")
    ));
}

#[test]
fn comptime_proc_type_calls_accept_mixed_type_and_value_arguments() {
    let source = r#"
            Array :: comptime proc(T: type, N: i32) type {
                return struct {
                    items: []T,
                    len: u64,
                }
            }

            main :: proc(arr: Array(i32, 4)) u64 {
                return arr.len
            }
        "#;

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
            .any(|decl| matches!(decl, Decl::Struct(item) if item.name == "Array(i32, 4)"))
    );
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    assert!(
        matches!(main.params[0].binding.ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == "Array(i32, 4)")
    );
}

#[test]
fn comptime_proc_type_calls_accept_allocator_arguments() {
    let source = r#"
            ArrayList :: comptime proc(T: type, A: Allocator) type {
                return struct {
                    items: []T,
                    len: u64,
                }
            }

            main :: proc(list: ArrayList(i32, .c_alloc)) u64 {
                return list.len
            }
        "#;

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
        analyzed.module.decls.iter().any(
            |decl| matches!(decl, Decl::Struct(item) if item.name == "ArrayList(i32, .c_alloc)")
        )
    );
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    assert!(
        matches!(main.params[0].binding.ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == "ArrayList(i32, .c_alloc)")
    );
}

#[test]
fn local_struct_aliases_can_be_reused_in_later_local_type_fields() {
    let source = r#"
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
        "#;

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
        .find(|decl| matches!(decl, Decl::Struct(item) if item.name == "Wrap(i32)"))
        .expect("generated Wrap(i32) struct")
    else {
        unreachable!();
    };
    assert!(
        matches!(wrap.fields[0].ty, Type::Aggregate(ref aggregate) if aggregate.name.as_ref() == "Wrap(i32)::Inner")
    );
}

#[test]
fn structs_use_c_style_field_order_and_padding_by_default() {
    let source = r#"
            Demo :: struct {
                a : u8,
                b : u64,
                c : u16,
            }
        "#;

    let parsed = parse(source);
    let table = collect_struct_table(&parsed.module);
    let layout = &table.get("Demo").unwrap().layout;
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
fn nested_structs_and_builtin_views_have_layouts() {
    let source = r#"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }
        "#;

    let parsed = parse(source);
    let table = collect_struct_table(&parsed.module);
    let vec2_ty = Type::Aggregate(table.aggregate_type("Vec2").expect("Vec2 aggregate type"));
    let vec2 = layout_of_type(&vec2_ty, &table, default_target_layout()).expect("Vec2 layout");
    let slice = layout_of_type(
        &Type::Slice {
            element: Arc::new(Type::I32),
            zero_terminated: false,
            mutable: false,
            gc_managed: false,
            allocator: None,
        },
        &table,
        default_target_layout(),
    )
    .expect("slice layout");
    let string =
        layout_of_type(&Type::String, &table, default_target_layout()).expect("string layout");

    assert_eq!(vec2.size, 8);
    assert_eq!(vec2.align, 4);
    assert_eq!(slice.size, 16);
    assert_eq!(slice.align, 8);
    assert_eq!(string.size, 16);
    assert_eq!(string.align, 8);
}

#[test]
fn structs_are_c_abi_compatible_by_default_for_plain_fields() {
    let source = r#"
            Color :: struct {
                r : u8,
                g : u8,
                b : u8,
                a : u8,
            }
        "#;

    let parsed = parse(source);
    let table = collect_struct_table(&parsed.module);
    let color_ty = Type::Aggregate(table.aggregate_type("Color").expect("Color aggregate type"));
    let color = layout_of_type(&color_ty, &table, default_target_layout()).expect("Color layout");
    let info = table
        .get_aggregate(match &color_ty {
            Type::Aggregate(aggregate) => aggregate,
            _ => panic!("expected aggregate type"),
        })
        .expect("Color info");

    assert_eq!(color.size, 4);
    assert_eq!(color.align, 1);
    assert_eq!(info.layout.fields.len(), 4);
    assert_eq!(info.layout.fields[0].name, "r");
    assert_eq!(info.layout.fields[0].offset, 0);
    assert_eq!(info.layout.fields[1].name, "g");
    assert_eq!(info.layout.fields[1].offset, 1);
    assert_eq!(info.layout.fields[2].name, "b");
    assert_eq!(info.layout.fields[2].offset, 2);
    assert_eq!(info.layout.fields[3].name, "a");
    assert_eq!(info.layout.fields[3].offset, 3);
}

#[test]
fn reports_recursive_struct_layouts_as_diagnostics() {
    let source = r#"
            Node :: struct {
                next : Node,
            }
        "#;

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let diagnostics = validate_struct_layouts_from_heads(heads.iter());

    assert!(diagnostics.iter().any(|diag| {
        diag.message
            .contains("recursive struct layout is not supported")
    }));
}

#[test]
fn allows_recursive_structs_through_pointer_fields() {
    let source = r#"
            Node :: struct {
                value : i32,
                next : ^Node,
            }
        "#;

    let parsed = parse(source);
    let heads = collect_decl_heads(
        &parsed.module,
        &ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let diagnostics = validate_struct_layouts_from_heads(heads.iter());
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let table = collect_struct_table(&parsed.module);
    let node_ty = Type::Aggregate(table.aggregate_type("Node").expect("Node aggregate type"));
    let node = layout_of_type(&node_ty, &table, default_target_layout()).expect("Node layout");
    assert_eq!(node.align, 8);
    assert_eq!(node.size, 16);
}

#[test]
fn allows_mut_pointer_values_for_immutable_pointer_fields() {
    let source = r#"
            Tail :: struct {
                value : i32,
            }

            Node :: struct {
                next : ^Tail,
            }

            main :: proc() i32 {
                tail : Tail = Tail.{
                    value: 1,
                }
                node : Node = Node.{
                    next: ^tail,
                }
                return node.next^.value
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_immutable_pointer_values_for_mut_pointer_fields() {
    let source = r#"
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
        "#;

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
fn analyzes_for_range_and_slice_bindings() {
    let source = r#"
            main :: proc(args: []string) u64 {
                total : i64 = 0
                for 0..<5 |index| {
                    total = total + index
                }
                count : u64 = 0
                for args |item| {
                    match item {
                        "x" => {
                            count = count + 1
                        }
                        _ => {
                        }
                    }
                }
                for args |index, item| {
                    count = index + 1
                }
                return count
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };

    let Stmt::For(range_for) = &main.body.statements[1] else {
        panic!("expected range for");
    };
    assert!(matches!(
        range_for.source,
        ForSource::Range {
            inclusive: false,
            ref ty,
            ..
        } if *ty == Type::I64
    ));
    assert_eq!(range_for.bindings.len(), 1);
    assert_eq!(range_for.bindings[0].ty, Type::I64);

    let Stmt::For(slice_item_for) = &main.body.statements[3] else {
        panic!("expected slice item for");
    };
    assert!(matches!(
        slice_item_for.source,
        ForSource::Slice {
            ref element_ty,
            ..
        } if *element_ty == Type::String
    ));
    assert_eq!(slice_item_for.bindings.len(), 1);
    assert_eq!(slice_item_for.bindings[0].ty, Type::String);

    let Stmt::For(slice_index_for) = &main.body.statements[4] else {
        panic!("expected slice index for");
    };
    assert_eq!(slice_index_for.bindings.len(), 2);
    assert_eq!(slice_index_for.bindings[0].ty, Type::U64);
    assert_eq!(slice_index_for.bindings[1].ty, Type::String);
}

#[test]
fn analyzes_while_statements_with_bool_conditions() {
    let source = r#"
            main :: proc() i32 {
                count : i32 = 0
                keep_going : bool = true
                while keep_going {
                    count = count + 1
                    keep_going = false
                }
                return count
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected proc");
    };
    let Stmt::While(while_stmt) = &main.body.statements[2] else {
        panic!("expected while");
    };
    assert_eq!(while_stmt.condition.ty, Type::Bool);
    assert_eq!(while_stmt.body.statements.len(), 2);
}

#[test]
fn rejects_address_of_non_place_expressions() {
    let source = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                ptr :: ^add_one(1)
                return 0
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("cannot take the address of a non-place expression")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn analyzes_option_types_and_some_match_bindings() {
    let source = r#"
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
        "#;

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
    assert!(matches!(
        arms[0].pattern,
        MatchPattern::OptionSome {
            binding: Some(ref binding),
            ..
        } if matches!(&binding.ty, Type::Pointer { pointee, mutable: false, .. } if matches!(pointee.as_ref(), Type::Aggregate(aggregate) if aggregate.name.as_ref() == "Node"))
    ));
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
    let source = r#"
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
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("cannot dereference nullable pointer; handle `?T` with `match` first")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_field_access_on_nullable_values_without_match() {
    let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                maybe : ?Pair = None
                return maybe.left
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| diag.message.contains("handle it with `match` first")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_binding_nullable_value_as_nonnullable_without_match() {
    let source = r#"
            main :: proc() i32 {
                maybe : ?i32 = None
                value : i32 = maybe
                return 0
            }
        "#;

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
    let source = r#"
            main :: proc() i32 {
                value : i32 = 0
                maybe : ?i32 = None
                value = maybe
                return 0
            }
        "#;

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
    let source = r#"
            main :: proc() i32 {
                maybe : ?i32 = None
                return maybe
            }
        "#;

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
    let source = r#"
            use_value :: proc(value: i32) i32 {
                return value
            }

            main :: proc() i32 {
                maybe : ?i32 = None
                return use_value(maybe)
            }
        "#;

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
fn analyzes_tag_constructors_and_match_bindings() {
    let source = r#"
            MyTag :: tag {
                num : i32,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Struct(tag) = &analyzed.module.decls[0] else {
        panic!("expected tag decl");
    };
    assert!(matches!(tag.kind, super::AggregateKind::Tag));

    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        value.kind,
        super::ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            ..
        } if tag_name == "MyTag" && variant_name == "num"
    ));
    let Stmt::Match { arms, .. } = &main.body.statements[1] else {
        panic!("expected match");
    };
    assert!(matches!(
        arms[0].pattern,
        MatchPattern::TagVariant {
            ref name,
            binding: Some(ref binding),
            ..
        } if name == "num" && binding.ty == Type::I32
    ));
}

#[test]
fn analyzes_tag_constructor_with_struct_payload() {
    let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            MyTag :: tag {
                pair : Pair,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.pair{Pair.{
                    left: 10,
                    right: 32,
                }}
                match value {
                    .pair |item| => {
                        return item.right
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[2] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        value.kind,
        super::ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            value: Some(ref value),
        } if tag_name == "MyTag"
            && variant_name == "pair"
            && value.ty == aggregate("Pair")
    ));
}

#[test]
fn analyzes_empty_tag_variant_construction_and_pattern() {
    let source = r#"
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
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected binding");
    };
    assert!(matches!(
        value.kind,
        super::ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            value: None,
        } if tag_name == "MyTag" && variant_name == "empty"
    ));
    let Stmt::Match { arms, .. } = &main.body.statements[1] else {
        panic!("expected match");
    };
    assert!(matches!(
        arms[0].pattern,
        MatchPattern::TagVariant {
            ref name,
            binding: None,
            ..
        } if name == "empty"
    ));
}

#[test]
fn analyzes_error_declarations_and_bare_error_values() {
    let source = r#"
            MyError :: error {
                not_found,
                bad_input,
            }

            main :: proc() MyError {
                return MyError.not_found
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );

    let Decl::Struct(error_set) = &analyzed.module.decls[0] else {
        panic!("expected error decl");
    };
    assert!(matches!(error_set.kind, super::AggregateKind::Tag));
    assert!(error_set.fields.iter().all(|field| field.ty == Type::Unit));

    let Decl::Proc(main) = &analyzed.module.decls[1] else {
        panic!("expected proc");
    };
    let Stmt::Return {
        value: Some(value), ..
    } = &main.body.statements[0]
    else {
        panic!("expected return");
    };
    assert!(matches!(
        value.kind,
        super::ExprKind::TagValueLiteral {
            ref tag_name,
            ref variant_name,
            value: None,
        } if tag_name == "MyError" && variant_name == "not_found"
    ));
}

#[test]
fn analyzes_error_union_wrapping_and_matching() {
    let source = r#"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            main :: proc() i32 {
                result : MyError!i32 = parse(false)
                match result {
                    .err |err| => {
                        match err {
                            .not_found => {
                                return 42
                            }
                        }
                    }
                    .ok |value| => {
                        return value
                    }
                }
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn analyzes_try_and_catch_give() {
    let source = r#"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            wrap :: proc(flag: bool) MyError!i32 {
                value := try parse(flag)
                return value + 1
            }

            main :: proc() i32 {
                value := wrap(false) catch |err| {
                    match err {
                        .not_found => {
                            give 42
                        }
                    }
                }
                return value
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn analyzes_try_against_current_proc_not_sibling_proc_in_same_container() {
    let source = r#"
            MyError :: error {
                not_found,
            }

            helper :: proc() i32 {
                return 0
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            wrap :: proc(flag: bool) MyError!i32 {
                value := try parse(flag)
                return value
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_give_outside_catch() {
    let source = r#"
            main :: proc() i32 {
                give 1
                return 0
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(analyzed.diagnostics.iter().any(|diag| {
        diag.message
            .contains("`give` is only valid inside `catch` blocks")
    }));
}

#[test]
fn analyzes_orelse() {
    let source = r#"
            main :: proc() i32 {
                maybe : ?i32 = None
                value := maybe orelse 2
                return value
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn diagnoses_nullable_argument_use_with_match_guidance() {
    let source = r#"
            takes :: proc(value: i32) void {}

            main :: proc() void {
                maybe : ?i32 = None
                takes(maybe)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|diag| { diag.message.contains("Handle `?T` with `match` first") })
    );
}

#[test]
fn diagnoses_error_union_argument_use_with_try_catch_match_guidance() {
    let source = r#"
            MyError :: error {
                bad,
            }

            parse :: proc() MyError!i32 {
                return MyError.bad
            }

            takes :: proc(value: i32) void {}

            main :: proc() void {
                takes(parse())
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(analyzed.diagnostics.iter().any(|diag| {
        diag.message
            .contains("Handle the error union with `try`, `catch`, or `match`")
    }));
}

#[test]
fn diagnoses_unhandled_error_union_binding_with_guidance() {
    let source = r#"
            MyError :: error {
                bad,
            }

            parse :: proc() MyError!i32 {
                return MyError.bad
            }

            main :: proc() void {
                value : i32 = parse()
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(analyzed.diagnostics.iter().any(|diag| {
        diag.message
            .contains("Handle the error union with `try`, `catch`, or `match`")
    }));
}

#[test]
fn rejects_mem_copy_when_source_and_destination_are_the_same_slice() {
    let source = r#"
            main :: proc(items: []mut i32) void {
                @memCopy(items, items)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("@memCopy source and destination overlap")),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag.span.is_some()),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn rejects_mem_copy_n_when_known_ranges_overlap() {
    let source = r#"
            main :: proc(items: []mut i32) void {
                @memCopyN(items[0..2], items[1..3], 2)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.iter().any(|diag| diag
            .message
            .contains("@memCopyN source and destination overlap")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn allows_mem_copy_n_when_known_ranges_are_disjoint() {
    let source = r#"
            main :: proc(items: []mut i32) void {
                @memCopyN(items[0..2], items[2..4], 2)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn generated_struct_methods_resolve_receiver_and_binding_types() {
    let source = r#"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size : u64,
                    items : []T,

                    append :: proc(self: ^mut ArrayList(T), A: Allocator, value: T) void {
                        self^.items.ptr[0] = value
                        self^.size = self^.size + 1
                    }
                }
            }

            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                list : ArrayList(i32) = ArrayList(i32).{
                    size: 0,
                    items: alloc.alloc(i32, 1),
                }
                list.append(alloc, 20)
                return list.items.ptr[0]
            }
        "#;

    let parsed = parse(source);
    let declared = build_declared_module(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    let collected = collect_registration_requests(&parsed.module, &declared);
    assert!(
        collected
            .requests
            .iter()
            .any(|request| matches!(request, RegistrationRequest::Proc { head, .. } if head.name == "append")),
        "{:?}",
        collected.requests
    );
    let elaborated = elaborate_declared_module_with_requests(&declared, collected.requests);
    assert_eq!(super::elaborated_heads(&elaborated.module).len(), 4);
    let typed = typecheck_elaborated_module(
        &parsed.module,
        &elaborated.module,
        &builtin_module_registry(),
    );
    let append = typed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "append" => Some(proc),
            _ => None,
        })
        .expect("generated append proc");
    assert!(matches!(
        append.params[0].binding.ty,
        Type::Pointer { ref pointee, .. }
            if matches!(pointee.as_ref(), Type::Aggregate(aggregate) if aggregate.module_key.is_some())
    ));

    let main = typed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "main" => Some(proc),
            _ => None,
        })
        .expect("main proc");
    let Stmt::Bind { binding, value, .. } = &main.body.statements[1] else {
        panic!("expected list binding");
    };
    assert!(matches!(
        binding.ty,
        Type::Aggregate(ref aggregate) if aggregate.module_key.is_some()
    ));
    assert!(matches!(
        value.ty,
        Type::Aggregate(ref aggregate) if aggregate.module_key.is_some()
    ));
}

#[test]
fn slice_index_expressions_use_element_type() {
    let source = r#"
            main :: proc(items: []i32) i32 {
                value :: items[0]
                return value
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

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    let Stmt::Bind { value, binding, .. } = &main.body.statements[0] else {
        panic!("expected value binding");
    };
    assert_eq!(binding.ty, Type::I32);
    assert_eq!(value.ty, Type::I32);
    assert!(matches!(value.kind, super::ExprKind::SliceIndex(_, _)));
}

#[test]
fn slice_index_assignment_targets_use_element_type() {
    let source = r#"
            main :: proc(items: []mut i32) void {
                items[0] = 7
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
        [super::PlaceProjection::Index(index)] if index.ty == Type::ConstInt
    ));
}

#[test]
fn unknown_length_array_index_expressions_use_element_type() {
    let source = r#"
            main :: proc(items: [*]i32) i32 {
                value :: items[0]
                return value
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

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    let Stmt::Bind { value, binding, .. } = &main.body.statements[0] else {
        panic!("expected value binding");
    };
    assert_eq!(binding.ty, Type::I32);
    assert_eq!(value.ty, Type::I32);
    assert!(matches!(value.kind, super::ExprKind::SliceIndex(_, _)));
}

#[test]
fn unknown_length_array_fields_are_not_available() {
    let source = r#"
            main :: proc(items: [*]i32) u64 {
                return items.len
            }
        "#;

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
    let source = r#"
            use_items :: proc(items: [*]mut i32) i32 {
                items[0] = 7
                return items[0]
            }

            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                items :: alloc.alloc(i32, 4)
                return use_items(@ptrCast([*]mut i32, items))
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
fn rejects_implicit_slice_to_unknown_length_array() {
    let source = r#"
            use_items :: proc(items: [*]mut i32) i32 {
                return items[0]
            }

            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                items :: alloc.alloc(i32, 4)
                return use_items(items)
            }
        "#;

    let parsed = parse(source);
    let analyzed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("src/main.ysa".to_string().into()),
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("expects `[*]mut i32` but got `[](.c_alloc)mut i32`")),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn mutable_unknown_length_array_views_allow_index_assignment() {
    let source = r#"
            main :: proc(items: [*]mut i32) i32 {
                items[0] = 7
                return items[0]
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
fn readonly_unknown_length_array_views_reject_index_assignment() {
    let source = r#"
            main :: proc(items: [*]i32) i32 {
                items[0] = 7
                return items[0]
            }
        "#;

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
    let source = r#"
            main :: proc(items: mut [*]i32) i32 {
                items[0] = 7
                return items[0]
            }
        "#;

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
    let source = r#"
            main :: proc() i32 {
                items : [3]i32 : [1, 2, 3]
                value :: items[1]
                return value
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
    assert!(matches!(value.kind, super::ExprKind::SliceIndex(_, _)));
}

#[test]
fn mutable_fixed_array_bindings_allow_index_assignment() {
    let source = r#"
            main :: proc() i32 {
                items : mut [3]i32 = [1, 2, 3]
                items[1] = 7
                return items[1]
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
fn readonly_fixed_array_bindings_reject_index_assignment() {
    let source = r#"
            main :: proc() i32 {
                items : [3]i32 : [1, 2, 3]
                items[1] = 7
                return items[1]
            }
        "#;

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
    let source = r#"
            main :: proc(items: []i32) ^mut i32 {
                return ^items[0]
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
        super::ExprKind::AddressOf(ref inner) if matches!(inner.kind, super::ExprKind::SliceIndex(_, _))
    ));
    assert!(matches!(value.ty, Type::Pointer { mutable: true, .. }));
}

#[test]
fn analyzes_logical_not_and_rotate_operators() {
    let source = r#"
            main :: proc() i32 {
                flag :: not false
                left :: 1 bRotL 3
                right :: 8 bRotR 2
                match flag {
                    true => {
                        return left + right
                    }
                    false => {
                        return 0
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

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    let Stmt::Bind { value, .. } = &main.body.statements[0] else {
        panic!("expected flag binding");
    };
    assert!(matches!(value.kind, super::ExprKind::Not(_)));
    assert_eq!(value.ty, Type::Bool);
}

#[test]
fn classifies_supported_native_c_aggregate_shapes() {
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Color",
            &[Type::U8, Type::U8, Type::U8, Type::U8],
            Target::LINUX_X86_64
        )
        .unwrap(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: 4 })
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Pair",
            &[
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: false,
                    gc_managed: false,
                    allocator: None,
                },
                Type::U64,
            ],
            Target::LINUX_X86_64
        )
        .unwrap(),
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
        .unwrap(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Vector2F32)
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Rectangle",
            &[Type::F32, Type::F32, Type::F32, Type::F32],
            Target::LINUX_X86_64
        )
        .unwrap(),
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
        .unwrap(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: 8 })
    );
    assert_eq!(
        classify_native_c_aggregate_fields_pass_mode(
            "Mixed",
            &[Type::F32, Type::I32],
            Target::LINUX_X86_64
        )
        .unwrap(),
        NativeCAggregatePassMode::Direct(NativeCAbiRegisterKind::Integer { size: 8 })
    );
}

#[test]
fn mutable_slice_views_allow_index_assignment() {
    let source = r#"
            main :: proc(items: []mut i32) i32 {
                items[0] = 7
                return items[0]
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
fn readonly_slice_views_reject_index_assignment() {
    let source = r#"
            main :: proc(items: []i32) i32 {
                items[0] = 7
                return items[0]
            }
        "#;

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
