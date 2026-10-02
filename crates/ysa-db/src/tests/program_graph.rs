use ysa_diagnostics::Span;

trait RequiredOption<T> {
    fn required(self) -> T;
    fn required_with(self, context: &str) -> T;
}

impl<T> RequiredOption<T> for Option<T> {
    fn required(self) -> T {
        self.required_with("expected test value")
    }

    fn required_with(self, context: &str) -> T {
        let Some(value) = self else {
            panic!("{context}");
        };
        value
    }
}

impl<T, E: std::fmt::Debug> RequiredOption<T> for Result<T, E> {
    fn required(self) -> T {
        self.required_with("expected successful test result")
    }

    fn required_with(self, context: &str) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }
}
use ysa_sema::{Decl, Type};

use super::{Database, program_graph_query};

#[test]
fn reachable_graph_keeps_multiple_specializations_of_same_proc() {
    let source = r"
            pub identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                left :: identity(i32, 20)
                right :: identity(u64, 22)
                return left + @intCast(i32, right)
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let graph = program_graph_query(&db, db.lookup_source(source_id));
    let module = graph
        .modules
        .iter()
        .find(|module| module.source == db.lookup_source(source_id))
        .required();
    let mut instantiated = module
        .typed
        .module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            Decl::Proc(proc)
                if proc.name == "identity" && proc.canonical_path.instantiation.is_some() =>
            {
                Some(proc.return_type.display())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    instantiated.sort();

    assert_eq!(instantiated, vec!["i32", "u64"]);
}

#[test]
fn reachable_graph_specializes_imported_generic_in_owner_module() {
    let main = r#"
            gen :: @import("./gen.ysa")

            main :: proc() i32 {
                return gen.identity(i32, 20)
            }
        "#;
    let generic_module = r"
            pub identity :: proc(T: type, value: T) T {
                return value
            }
        ";

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    let gen_id = db.insert_source("src/gen.ysa", generic_module);
    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let graph = program_graph_query(&db, db.lookup_source(main_id));
    let gen_module = graph
        .modules
        .iter()
        .find(|module| module.source == db.lookup_source(gen_id))
        .required();
    assert!(
        gen_module.typed.module.decls.iter().any(|decl| matches!(
            decl,
            Decl::Proc(proc)
                if proc.name == "identity"
                    && proc.canonical_path.instantiation.as_deref() == Some("i32")
                    && proc.return_type == Type::I32
        )),
        "{:?}",
        gen_module.typed.module.decls
    );
}

#[test]
fn specialized_procedure_calls_use_runtime_signatures() {
    let source = r"
        measure :: proc(T: type) u64 { return @intCast(u64, @sizeOf(T)) }
        add :: proc(T: type, left: T, right: T) T { return left + right }
        main :: proc() u64 { return measure(u64)() + add(u64)(20, 14) }
    ";
    let (mut db, source_id) = Database::from_source("src/main.ysa", source).required();
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let invalid = source.replace("add(u64)(20, 14)", "add(u64)(true, 14)");
    db.update_source(source_id, &invalid);
    let diagnostics = db.mir_diagnostics(source_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| {
            matches!(
                &diagnostic.kind,
                ysa_diagnostics::DiagnosticKind::CallArgumentTypeMismatch { expected, actual, .. }
                    if expected == "u64" && actual == "bool"
            )
        })
        .required();
    let offset = invalid.find("true").required();
    assert_eq!(diagnostic.span, Some(Span::new(offset, offset + 4)));
}

#[test]
fn imported_generic_measures_caller_aggregate_layout() {
    let mut db = Database::new();
    let main_id = db.insert_source(
        "src/main.ysa",
        r#"
            helper :: @import("./helper.ysa")
            Record :: struct { marker: u8, value: u64 }
            main :: proc() u64 {
                return helper.measure(Record, Record.{ marker: 1, value: 18 })
            }
        "#,
    );
    let helper_id = db.insert_source(
        "src/helper.ysa",
        r"
            Record :: struct { value: u8 }
            pub measure :: proc(T: type, value: T) u64 {
                return value.value + @intCast(u64, @sizeOf(T)) + @intCast(u64, @alignOf(T))
            }
        ",
    );
    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let invalid = "pub measure :: proc(T: type, value: T) u64 { return @intCast(u64, T) }";
    db.update_source(helper_id, invalid);
    let diagnostics = db.mir_diagnostics(main_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| {
            matches!(
                &diagnostic.kind,
                ysa_diagnostics::DiagnosticKind::BuiltinConversionNotAllowed { actual, .. }
                    if actual == "type"
            )
        })
        .required();
    let offset = invalid.rfind('T').required();
    assert_eq!(diagnostic.span, Some(Span::new(offset, offset + 1)));
    assert_eq!(diagnostic.source_path.as_deref(), Some("src/helper.ysa"));
}

#[test]
fn imported_generated_methods_resolve_reexported_signature_types() {
    let mut db = Database::new();
    let main_id = db.insert_source(
        "src/main.ysa",
        r#"
            interface :: @import("./api.ysa")
            generic :: @import("./generic.ysa")
            Unrelated :: struct { value: u64 }
            Another :: struct { value: u64 }
            main :: proc() i32 {
                box :: generic.Box(i32).{ value: 42 }
                return box.read(interface.Context.{}) catch |_| { return 1 }
            }
        "#,
    );
    db.insert_source(
        "src/api.ysa",
        r#"
            types :: @import("./types.ysa")
            pub Context :: types.Service
            pub Error :: types.Failure
        "#,
    );
    db.insert_source(
        "src/types.ysa",
        "pub Service :: struct {} pub Failure :: error { failed }",
    );
    let generic_id = db.insert_source(
        "src/generic.ysa",
        r#"
            api :: @import("./api.ysa")
            pub Box :: comptime proc(T: type) type {
                return struct {
                    value: T,
                    read :: proc(self: @This(), context: api.Context) api.Error!T {
                        _ = context
                        match self.value == 0 {
                            true => { return api.Error.failed }
                            false => {}
                        }
                        return self.value
                    }
                }
            }
        "#,
    );
    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let invalid = r#"
        api :: @import("./api.ysa")
        pub Box :: comptime proc(T: type) type {
            return struct {
                value: T,
                read :: proc(self: @This(), context: api.Context) api.Error!T {
                    _ = context
                    return missing
                }
            }
        }
    "#;
    db.update_source(generic_id, invalid);
    let diagnostics = db.mir_diagnostics(main_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| {
            matches!(
                &diagnostic.kind,
                ysa_diagnostics::DiagnosticKind::UnknownBinding { name } if name == "missing"
            )
        })
        .required();
    let offset = invalid.find("missing").required();
    assert_eq!(diagnostic.span, Some(Span::new(offset, offset + 7)));
    assert_eq!(diagnostic.source_path.as_deref(), Some("src/generic.ysa"));
}

#[test]
fn imported_generated_methods_keep_their_lexical_module() {
    let main = r#"
            gen :: @import("./gen.ysa")

            main :: proc() i32 {
                value : gen.Box(i32) = gen.Box(i32).{value: 42}
                return value.read()
            }
        "#;
    let generic_module = r"
            helper :: proc(T: type, value: T) T {
                return value
            }

            pub Box :: comptime proc(T: type) type {
                return struct {
                    value : T,

                    read :: proc(self: @This()) T {
                        return helper(T, self.value)
                    }
                }
            }
        ";

    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    let gen_id = db.insert_source("src/gen.ysa", generic_module);
    let elaborated = db.elaborated_module(main_id);
    let expected_origin = db.declared_module(gen_id).value.module_key.clone();
    let expected_origin_id = db.declared_module(gen_id).value.module_id;
    let gen_typed = db.typed_module(gen_id);
    assert!(
        gen_typed
            .value
            .module
            .decls
            .iter()
            .any(|decl| matches!(decl, Decl::Proc(proc) if proc.name == "helper")),
        "{:?}",
        gen_typed.value.module.decls
    );
    assert!(
        elaborated
            .value
            .module
            .generated_decls
            .iter()
            .all(|decl| decl.provenance.origin_module_key == expected_origin),
        "{:?}",
        elaborated.value.module.generated_decls
    );
    assert!(
        elaborated
            .value
            .module
            .generated_decls
            .iter()
            .all(|decl| decl.provenance.origin_module_id == expected_origin_id),
        "{:?}",
        elaborated.value.module.generated_decls
    );
    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn program_graph_records_reified_specializations() {
    let source = r"
            pub identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                left :: identity(i32, 20)
                right :: identity(u64, 22)
                return left + @intCast(i32, right)
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let diagnostics = db.mir_diagnostics(source_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");

    let graph = program_graph_query(&db, db.lookup_source(source_id));
    let mut instantiations = graph
        .reified_specializations
        .iter()
        .map(|specialization| {
            (
                specialization.source.mangle(),
                specialization
                    .instantiated
                    .instantiation
                    .as_ref()
                    .required()
                    .to_string(),
            )
        })
        .collect::<Vec<_>>();
    instantiations.sort();

    assert_eq!(
        instantiations,
        vec![
            ("src/main.ysa::identity".to_string(), "i32".to_string()),
            ("src/main.ysa::identity".to_string(), "u64".to_string())
        ]
    );
}

#[test]
fn full_typed_module_uses_program_graph_specializations() {
    let source = r"
            pub identity :: proc(T: type, value: T) T {
                return value
            }

            main :: proc() i32 {
                return identity(i32, 20)
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let typed = db.full_typed_module(source_id).value;

    assert!(
        typed.module.decls.iter().any(|decl| matches!(
            decl,
            Decl::Proc(proc)
                if proc.name == "identity"
                    && proc.canonical_path.instantiation.as_deref() == Some("i32")
                    && proc.return_type == Type::I32
        )),
        "{:?}",
        typed.module.decls
    );
    let main = typed
        .module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.name == "main" => Some(proc),
            _ => None,
        })
        .required_with("main proc");
    let ysa_sema::Stmt::Return {
        value: Some(call), ..
    } = &main.body.statements[0]
    else {
        panic!("expected return call");
    };
    assert_eq!(
        call.resolved_to
            .as_ref()
            .and_then(|resolved| resolved.canonical_path.as_ref())
            .and_then(|path| path.instantiation.as_deref()),
        Some("i32")
    );
}

#[test]
fn specialized_proc_body_diagnostics_point_to_generic_source() {
    let source = r"
            bad :: proc(T: type, value: T) T {
                return true
            }

            main :: proc() i32 {
                return bad(i32, 1)
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let diagnostics = db.located_mir_diagnostics(source_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
        .unwrap_or_else(|| panic!("expected specialized return diagnostic: {diagnostics:?}"));
    let true_expr = source.find("true").required();

    assert_eq!(
        diagnostic.span,
        Some(Span::new(true_expr, true_expr + "true".len()))
    );
    assert_eq!(diagnostic.range.as_ref().required().start.line, 3);
}

#[test]
fn full_diagnostics_include_specialized_proc_body_errors() {
    let source = r"
            bad :: proc(T: type, value: T) T {
                return true
            }

            main :: proc() i32 {
                return bad(i32, 1)
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let diagnostics = db.located_full_diagnostics(source_id);
    let diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message.contains("Return type mismatch."))
        .unwrap_or_else(|| panic!("expected specialized return diagnostic: {diagnostics:?}"));
    let true_expr = source.find("true").required();

    assert_eq!(
        diagnostic.span,
        Some(Span::new(true_expr, true_expr + "true".len()))
    );
}

#[test]
fn duplicate_native_export_aliases_across_modules_are_located() {
    let main = r#"
        dependency :: @import("./dependency.ysa")
        @export(.c, "root_symbol", root_proc, [.alias("duplicate_symbol")])
        root_proc :: proc() i32 { return dependency.value() }
    "#;
    let dependency = r#"
        @export(.c, "duplicate_symbol", value)
        pub value :: proc() i32 { return 1 }
    "#;
    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/dependency.ysa", dependency);

    let diagnostics = db.full_diagnostics(main_id);
    assert!(
        diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.kind,
                ysa_diagnostics::DiagnosticKind::InvalidExport { .. }
            ) && diagnostic.span.is_some()
                && diagnostic.source_path.is_some()
                && diagnostic.message.contains("duplicate_symbol")
        }),
        "{diagnostics:?}"
    );
}

#[test]
fn imported_aggregate_layouts_compose_inside_local_structs() {
    let main = r#"
        dependency :: @import("./dependency.ysa")
        Outer :: struct { inner: dependency.Inner }
        main :: proc() i32 {
            value :: Outer.{ inner: dependency.Inner.{ number: 42 } }
            return value.inner.number
        }
    "#;
    let dependency = "pub Inner :: struct { number: i32 }";
    let mut db = Database::new();
    let main_id = db.insert_source("src/main.ysa", main);
    db.insert_source("src/dependency.ysa", dependency);

    let diagnostics = db.mir_diagnostics(main_id);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let mir = db.mir(main_id).value.required();
    assert!(mir.structs.values().any(|shape| shape.name == "Inner"));
    assert!(mir.structs.values().any(|shape| shape.name == "Outer"));
}

#[test]
fn hover_reports_slice_and_pointer_types() {
    let source = r"
            main :: proc(
                bytes: []u8,
            ) u64 {
                length : u64 : bytes.len
                head : [*]u8 : bytes.ptr
                return length
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let len_use = source.find("bytes.len").required() + "bytes.".len();
    let ptr_use = source.find("bytes.ptr").required() + "bytes.".len();

    assert_eq!(db.hover_at(source_id, len_use).required().ty, "u64");
    assert_eq!(db.hover_at(source_id, ptr_use).required().ty, "[*]u8");
}

#[test]
fn mir_query_does_not_panic_on_struct_type_literals_in_proc_bodies() {
    let source = r"
            main :: proc() {
                t :: struct {
                    x : i32,
                }
            }
        ";

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let mir = db.mir(source_id).value.required();

    assert_eq!(mir.functions.len(), 1);
    assert!(!mir.functions[0].blocks.is_empty());
}

#[test]
fn mir_query_does_not_panic_on_import_aliases_in_proc_bodies() {
    let source = r#"
            main :: proc() i32 {
                std :: @import("std")
                debug :: std.debug
                value : i32 = 7
                return value
            }
        "#;

    let (db, source_id) = Database::from_source("src/main.ysa", source).required();
    let mir = db.mir(source_id).value.required();

    assert_eq!(mir.functions.len(), 1);
    assert!(!mir.functions[0].blocks.is_empty());
}
