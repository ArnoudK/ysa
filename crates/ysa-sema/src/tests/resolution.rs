use super::helpers::*;
use crate::*;

#[test]
fn qualified_standard_library_aliases_do_not_recurse() {
    let parsed = parse(
        r#"
            std :: @import("std")

            main :: proc() i32 {
                io :: std.io.sync()
                match io.cancel_requested() {
                    true => { return 1 }
                    false => { return 42 }
                }
            }
        "#,
    );
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn builds_canonical_paths_for_nested_items_and_instantiations() {
    let source = r"
            Vec2 :: struct {
                zero :: proc() i64 {
                    return 0
                }
            }
        ";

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
    let source = r"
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
fn resolves_slice_pointer_and_string_types() {
    let source = r"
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
fn coerces_negative_const_ints_without_truncation() {
    let source = r"
            main :: proc() i32 {
                value : i32 : -12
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
}
#[test]
fn generated_struct_methods_resolve_receiver_and_binding_types() {
    let source = r"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size : u64,
                    items : []mut T,

                    append :: proc(self: ^mut ArrayList(T), value: T) void {
                        self^.items.ptr[0] = value
                        self^.size = self^.size + 1
                    }
                }
            }

            main :: proc() i32 {
                storage : mut [1]i32 = @splat([1]i32, 0)
                list : mut ArrayList(i32) = ArrayList(i32).{
                    size: 0,
                    items: @sliceFromPtr(@ptrCast([*]mut i32, ^storage[0]), 1),
                }
                list.append(20)
                return list.items.ptr[0]
            }
        ";

    let parsed = parse(source);
    let declared = build_declared_module(
        &parsed.module,
        standalone_source_module_id(),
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
    assert_eq!(elaborated_heads(&elaborated.module).len(), 4);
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
        .required_with("generated append proc");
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
        .required_with("main proc");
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
