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
