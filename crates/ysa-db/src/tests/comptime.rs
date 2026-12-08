use super::Database;

#[test]
fn imported_tag_identity_survives_constants_parameters_and_returns() {
    let mut db = Database::new();
    db.insert_source("src/errors.ysa", "pub Result :: error { failed }");
    db.insert_source(
        "src/payload.ysa",
        r"
        pub Result :: tag { selected: i32 }
        pub selected :: Result.selected{7}
    ",
    );
    let source = r#"
        errors :: @import("./errors.ysa")
        payload :: @import("./payload.ysa")
        completed :: payload.selected
        failed :: errors.Result.failed
        Failure :: errors.Result
        Choice :: payload.Result

        wrap :: comptime proc(input: Failure!Choice) Failure!Choice {
            return input
        }
        Pick :: comptime proc(input: Failure!Choice, expect_error: bool) type {
            match wrap(input) {
                .err |_| => { @assert(expect_error) }
                .ok |_| => { @assert(not expect_error) }
            }
            return struct { number: i32 }
        }
        Holder :: struct {
            direct_success: Pick(payload.Result.selected{7}, false),
            constant_success: Pick(completed, false),
            direct_error: Pick(errors.Result.failed, true),
            constant_error: Pick(failed, true),
        }
        main :: proc() void {}
    "#;
    let root = db.insert_source("src/main.ysa", source);
    let diagnostics = db.full_diagnostics(root);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn cyclic_compile_time_constants_report_the_reference_location() {
    let mut db = Database::new();
    let source = "first :: second\nsecond :: first\nCheck :: comptime proc() type {\n    @assert(first)\n    return struct {}\n}\nHolder :: struct { field: Check() }";
    let root = db.insert_source("cycle.ysa", source);
    let diagnostics = db.full_diagnostics(root);
    let cycles = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.message.contains("cyclic compile-time constant"))
        .collect::<Vec<_>>();
    assert!(!cycles.is_empty(), "{diagnostics:?}");
    for diagnostic in cycles {
        assert_eq!(diagnostic.source_path.as_deref(), Some("cycle.ysa"));
        let Some(span) = diagnostic.span else {
            panic!("expected the cyclic reference location");
        };
        assert_eq!(&source[span.start..span.end], "first");
    }
}

#[test]
fn imported_constant_failures_keep_their_declaring_source() {
    let mut db = Database::new();
    let imported = "pub stopped :: @compileError(\"constant failed\")";
    db.insert_source("src/helper.ysa", imported);
    let root = db.insert_source("src/main.ysa", "helper :: @import(\"./helper.ysa\")\nCheck :: comptime proc() type {\n    @assert(helper.stopped)\n    return struct {}\n}\nHolder :: struct { field: Check() }");
    let diagnostics = db.full_diagnostics(root);
    let errors = diagnostics
        .iter()
        .filter(|diagnostic| matches!(&diagnostic.kind, ysa_diagnostics::DiagnosticKind::CompileError { message } if message == "constant failed"))
        .collect::<Vec<_>>();
    assert!(!errors.is_empty(), "{diagnostics:?}");
    for diagnostic in errors {
        assert_eq!(diagnostic.source_path.as_deref(), Some("src/helper.ysa"));
        let Some(span) = diagnostic.span else {
            panic!("expected the constant expression location");
        };
        assert_eq!(
            &imported[span.start..span.end],
            "@compileError(\"constant failed\")"
        );
    }
}

#[test]
fn assertion_captures_follow_catch_evaluation_and_mark_skipped_fallbacks() {
    for (fail, expected_call, expected_fallback) in [
        (false, "ok(false)", "<not evaluated>"),
        (true, "error(.bad)", "false"),
    ] {
        let mut db = Database::new();
        let source = format!(
            r#"
            Failure :: error {{ bad }}
            fetch :: comptime proc(fail: bool) Failure!bool {{
                match fail {{ true => {{ return Failure.bad }} false => {{ return false }} }}
            }}
            Checked :: comptime proc(fail: bool, fallback: bool) type {{
                @assert(fetch(fail) catch |_| {{
                    for 0..<2 |attempt| {{
                        match attempt {{ 0 => {{ continue }} _ => {{ give fallback }} }}
                    }}
                    give true
                }}, "expected failure")
                return struct {{}}
            }}
            Holder :: struct {{ field: Checked({fail}, false) }}
        "#
        );
        let root = db.insert_source("catch-assertion.ysa", source.clone());
        let diagnostics = db.full_diagnostics(root);
        let Some(diagnostic) = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.message.contains("expected failure"))
        else {
            panic!("expected assertion report: {diagnostics:?}");
        };
        assert_eq!(
            diagnostic.source_path.as_deref(),
            Some("catch-assertion.ysa")
        );
        let Some(span) = diagnostic.span else {
            panic!("expected assertion location");
        };
        assert!(source[span.start..].starts_with("@assert("));
        assert!(
            diagnostic
                .message
                .contains(&format!("fetch(fail) = {expected_call}")),
            "{diagnostic:?}"
        );
        assert!(
            diagnostic
                .message
                .contains(&format!("fallback = {expected_fallback}")),
            "{diagnostic:?}"
        );
        let expected_attempt = if fail { "1" } else { "<not evaluated>" };
        assert!(
            diagnostic
                .message
                .contains(&format!("attempt = {expected_attempt}")),
            "{diagnostic:?}"
        );
    }
}

#[test]
fn imported_generated_layouts_in_unexecuted_procs_refresh_after_edits() {
    let mut db = Database::new();
    let definition = "pub Box :: comptime proc(T: type) type { return struct { value: T } }";
    let imported_source = db.insert_source("src/types.ysa", definition);
    let source = r#"
        types :: @import("./types.ysa")
        unused :: comptime proc(number: i32) types.Box(i32) {
            @compileError("type checking must not execute this procedure")
            return types.Box(i32).{ value: number }
        }
        main :: proc() void {}
    "#;
    let root = db.insert_source("src/main.ysa", source);
    let typed = crate::full_typed_module_query(&db, db.lookup_source(root));
    assert!(typed.diagnostics.is_empty(), "{:?}", typed.diagnostics);

    db.update_source(
        imported_source,
        definition.replace("value: T", "value: bool"),
    );
    let typed = crate::full_typed_module_query(&db, db.lookup_source(root));
    let diagnostics = &typed.diagnostics;
    let mismatch = diagnostics.iter().find(|diagnostic| {
        matches!(&diagnostic.kind, ysa_diagnostics::DiagnosticKind::StructFieldTypeMismatch { field, expected, actual, .. }
            if field == "value" && expected == "bool" && actual == "i32")
    });
    let Some(mismatch) = mismatch else {
        panic!("{diagnostics:?}");
    };
    let Some(span) = mismatch.span else {
        panic!("{mismatch:?}");
    };
    assert_eq!(&source[span.start..span.end], "number");
    assert!(
        !diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("must not execute")),
        "{diagnostics:?}"
    );
}

#[test]
fn imported_factories_keep_their_origin_and_ignore_import_aliases() {
    let mut db = Database::new();
    db.insert_source(
        "src/(T).ysa",
        r"
        pub Make :: comptime proc(T: type) type {
            return struct {
                value: T,
                init :: proc(input: T) @This() { return @This().{ value: input } }
                get :: proc(self: Make(T)) T { return self.value }
            }
        }
        pub keep :: proc(T: type, input: Make(T)) Make(T) { return input }
    ",
    );
    db.insert_source(
        "src/booleans.ysa",
        r"
        pub Make :: comptime proc(T: type) type {
            _ = T
            return struct {
                value: bool,
                get :: proc(self: @This()) bool { return self.value }
            }
        }
    ",
    );
    let root = db.insert_source(
        "src/main.ysa",
        r#"
        integers :: @import("./(T).ysa")
        integers_again :: @import("./(T).ysa")
        booleans :: @import("./booleans.ysa")
        read :: proc(value: integers_again.Make(i32)) i32 { return value.get() }
        main :: proc() i32 {
            number :: integers.Make(i32).init(7)
            flag :: booleans.Make(i32).{ value: true }
            @assert(read(integers.keep(i32, number)) == 7)
            @assert(flag.get())
            return 0
        }
    "#,
    );
    let diagnostics = db.full_diagnostics(root);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let typed = db.full_typed_module(root).value;
    let factories = typed
        .module
        .decls
        .iter()
        .filter_map(|decl| match decl {
            ysa_sema::Decl::Struct(head) if head.generated_identity.is_some() => Some(head),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(factories.len(), 2);
    assert_ne!(factories[0].canonical_path, factories[1].canonical_path);
    assert_ne!(
        factories[0].generated_identity,
        factories[1].generated_identity
    );
}

#[test]
fn imported_factory_parse_errors_keep_their_source_location() {
    let mut db = Database::new();
    let imported = "pub Make :: comptime proc() type { return struct { value: i32, comptime get :: proc() i32 { return 7 } } }";
    db.insert_source("src/broken.ysa", imported);
    let root = db.insert_source(
        "src/main.ysa",
        "broken :: @import(\"./broken.ysa\")\nmain :: proc(value: broken.Make()) void {}",
    );
    let diagnostics = db.full_diagnostics(root);
    let primary = diagnostics.iter().find(|diagnostic| {
        matches!(
            diagnostic.kind,
            ysa_diagnostics::DiagnosticKind::ParseError { .. }
        ) && diagnostic
            .span
            .is_some_and(|span| &imported[span.start..span.end] == "comptime")
    });
    let Some(primary) = primary else {
        panic!("{diagnostics:?}");
    };
    assert_eq!(primary.source_path.as_deref(), Some("src/broken.ysa"));
}

#[test]
fn forwarded_factories_distinguish_same_named_types_from_different_modules() {
    let mut db = Database::new();
    db.insert_source("src/left.ysa", "pub Foo :: struct { value: i32 }");
    db.insert_source("src/right.ysa", "pub Foo :: struct { value: bool }");
    db.insert_source(
        "src/factory.ysa",
        r"
        pub Wrap :: comptime proc(T: type) type { return struct { value: T } }
        pub Forward :: comptime proc(T: type) type { return Wrap(T) }
    ",
    );
    let root = db.insert_source(
        "src/main.ysa",
        r#"
        left :: @import("./left.ysa")
        right :: @import("./right.ysa")
        factory :: @import("./factory.ysa")
        main :: proc() i32 {
            number :: factory.Forward(left.Foo).{ value: left.Foo.{ value: 41 } }
            flag :: factory.Forward(right.Foo).{ value: right.Foo.{ value: true } }
            @assert(flag.value.value)
            return number.value.value
        }
    "#,
    );
    let result = db.mir(root);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.value.is_some());
}
