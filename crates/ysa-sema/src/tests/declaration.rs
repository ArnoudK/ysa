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
        ModuleKey::SourcePath(crate::standard_library_module_path("file-test.ysa").into()),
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

#[test]
fn typed_module_constants_check_their_value_and_untyped_arrays_need_a_type() {
    let source = r"
Point :: struct { x: i32, y: i32 }
TABLE : [3]u32 : [1, 2, 3]
GRID : [2][2]u8 : [[1, 2], [3, 4]]
ORIGIN : Point : Point.{x: 1, y: 2}
SMALL : u8 : 300
LOOSE :: [1, 2, 3]
main :: proc() u32 {
    local :: [1.5, 2.5]
    typed : [2]f32 : [1.5, 2.5]
    index : u64 = 1
    return TABLE[index] + @intCast(u32, GRID[index][index])
}
";
    let analyzed = analyze(&parse(source).module);
    let found: Vec<_> = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let text = diagnostic
                .span
                .map_or("", |span| &source[span.start..span.end]);
            (diagnostic.message.as_str(), text)
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                "`300` does not fit in `u8`, whose values are 0 to 255",
                "300"
            ),
            (
                "`LOOSE` holds untyped numbers (`[3]untyped int`), which have no runtime type; declare its type, as in `LOOSE : [3]i64 : ...`",
                "LOOSE"
            ),
            (
                "`local` holds untyped numbers (`[2]untyped float`), which have no runtime type; declare its type, as in `local : [2]f64 : ...`",
                "local"
            ),
        ]
    );
}

/// Each diagnostic's message with the source text it points at, in source order.
fn located_messages<'a>(source: &'a str, analyzed: &'a AnalysisResult) -> Vec<(&'a str, &'a str)> {
    let mut found: Vec<_> = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.span.required_with("diagnostic span");
            (
                span.start,
                diagnostic.message.as_str(),
                &source[span.start..span.end],
            )
        })
        .collect();
    found.sort_unstable();
    found
        .into_iter()
        .map(|(_, message, text)| (message, text))
        .collect()
}

#[test]
fn unknown_type_names_are_reported_where_they_are_written() {
    let source = r"
Point :: struct { x: i32 }
Alias :: Point
shift :: proc(p: Piont, q: Alias) ?[]Pointt {
    return None
}
main :: proc() i32 {
    Local :: i32
    origin : Ponit = 1
    known : ^Local = @null(^i32)
    return 0
}
";
    let analyzed = analyze(&parse(source).module);
    assert_eq!(
        located_messages(source, &analyzed),
        [
            (
                "unknown type `Piont`; no type with that name is visible here",
                "Piont"
            ),
            (
                "unknown type `Pointt`; no type with that name is visible here",
                "Pointt"
            ),
            (
                "unknown type `Ponit`; no type with that name is visible here",
                "Ponit"
            ),
        ]
    );
}

#[test]
fn an_unknown_field_type_is_reported_once_at_its_field() {
    let source = r"
Node :: struct { value: i32, next: ?^Nod }
Holder :: struct { node: Node }
Inner :: struct { item: Itme }
Outer :: struct { inner: Inner }
Other :: struct { inner: Inner }
main :: proc() i32 {
    return 0
}
";
    let analyzed = analyze(&parse(source).module);
    assert_eq!(
        located_messages(source, &analyzed),
        [
            (
                "unknown type `Nod`; no type with that name is visible here",
                "next"
            ),
            (
                "unknown type `Itme`; no type with that name is visible here",
                "item"
            ),
        ]
    );
}
