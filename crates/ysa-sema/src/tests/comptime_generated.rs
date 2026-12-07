use super::helpers::*;
use crate::*;

#[test]
fn local_generated_types_use_their_iteration_context() {
    let source = r"
        Generated :: comptime proc() type {
            values : []type = [i32, bool]
            for values |index, T| {
                Local :: struct { value: T }
                match index { 0 => {} _ => { return Local } }
            }
            return struct { value: bool }
        }
        main :: proc() void {
            item :: Generated().{ value: true }
            _ = item
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let typed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("loop-types.ysa".into()),
    );
    assert!(typed.diagnostics.is_empty(), "{:?}", typed.diagnostics);
    let generated = typed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Struct(head) if head.name == r#"source:"loop-types.ysa"::Generated()"# => {
                Some(head)
            }
            _ => None,
        })
        .required();
    assert_eq!(generated.fields[0].ty, Type::Bool);
}

#[test]
fn local_generated_types_keep_their_factory_namespace() {
    let source = r"
        Integers :: struct {
            pub Make :: comptime proc() type {
                Local :: struct { value: i32 }
                return struct { inner: Local }
            }
        }
        Booleans :: struct {
            pub Make :: comptime proc() type {
                Local :: struct { value: bool }
                return struct { inner: Local }
            }
        }
        main :: proc() void {
            @assert(@sizeOf(Integers.Make()) == 4)
            @assert(@sizeOf(Booleans.Make()) == 1)
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let typed = analyze_with_module_key(
        &parsed.module,
        ModuleKey::SourcePath("namespace-types.ysa".into()),
    );
    assert!(typed.diagnostics.is_empty(), "{:?}", typed.diagnostics);
    let generated = typed
        .module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Struct(head) if head.name.ends_with("::Local") => Some(head),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(generated.len(), 2);
    assert_eq!(generated[0].fields[0].ty, Type::I32);
    assert_eq!(generated[1].fields[0].ty, Type::Bool);
    assert_ne!(
        generated[0].generated_identity,
        generated[1].generated_identity
    );
}

#[test]
fn nested_factory_arguments_keep_structural_value_identity() {
    let source = r"
        Make :: comptime proc(values: []i32) type {
            for values |index, value| {
                match index {
                    0 => { match value {
                        1 => { return struct { value: i32 } }
                        _ => { return struct { value: bool } }
                    } }
                    _ => {}
                }
            }
            return struct { value: bool }
        }
        Forward :: comptime proc(values: []i32) type { return Make(values) }
        main :: proc() void {
            first :: Forward([1, 2]).{ value: 7 }
            second :: Forward([3, 4]).{ value: true }
            _ = first
            _ = second
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}

#[test]
fn constant_aliases_and_literals_create_the_same_nominal_type() {
    let source = r"
        N :: 3
        Make :: comptime proc(value: i32) type {
            _ = value
            return struct { value: i32 }
        }
        consume :: proc(item: Make(3)) i32 { return item.value }
        main :: proc() i32 { return consume(Make(N).{ value: 7 }) }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
}
