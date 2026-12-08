use super::helpers::*;
use crate::*;

#[test]
fn invalid_core_builtin_diagnostics_are_structured() {
    let source = r"
            main :: proc() void {
                @withGC(1)
                _null_value := @null(i32)
                @compileError(1)
                _cast := @intCast(i32, false)
            }
        ";

    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinArgumentCountMismatch { builtin, expected }
                if builtin == "@withGC" && expected == "no arguments" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::NullRequiresPointerType { actual }
                if actual == "i32" && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        analyzed.diagnostics.iter().any(|diagnostic| matches!(
            &diagnostic.kind,
            DiagnosticKind::BuiltinConversionNotAllowed {
                builtin,
                actual,
                target,
            } if builtin == "@intCast"
                && actual == "bool"
                && target == "i32"
                && diagnostic.span.is_some()
        )),
        "{:?}",
        analyzed.diagnostics
    );
}
#[test]
fn float_conversions_reject_mismatched_operands_and_constants_out_of_range() {
    let source = r"
            WHOLE : u8 : @intFromFloat(u8, 255.9)
            main :: proc(count: u32, ratio: f64) void {
                _wrong_source := @floatFromInt(f32, ratio)
                _too_large := @intFromFloat(u8, 256.0)
                _not_float := @floatCast(f32, count)
                _whole := @intFromFloat(i32, ratio)
                _scaled := @floatFromInt(f64, count)
                _narrow := @floatCast(f32, ratio)
            }
        ";

    let analyzed = analyze(&parse(source).module);
    let mut rejected = analyzed
        .diagnostics
        .iter()
        .map(|diagnostic| match &diagnostic.kind {
            DiagnosticKind::BuiltinConversionNotAllowed {
                builtin,
                actual,
                target,
            } if diagnostic.span.is_some() => (builtin.as_str(), actual.as_str(), target.as_str()),
            _ => panic!("unexpected diagnostic {diagnostic:?}"),
        })
        .collect::<Vec<_>>();
    rejected.sort_unstable();
    assert_eq!(
        rejected,
        [
            ("@floatCast", "u32", "f32"),
            ("@floatFromInt", "f64", "f32"),
            ("@intFromFloat", "untyped float", "u8"),
        ]
    );
}

#[test]
fn accepts_unknown_length_array_types() {
    let source = r"
            main :: proc(bytes: [*:0]u8) void {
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

    let Decl::Proc(main) = &analyzed.module.decls[0] else {
        panic!("expected main proc");
    };
    assert!(matches!(
        main.params[0].binding.ty,
        Type::UnknownArray {
            zero_terminated: true,
            ..
        }
    ));
}

#[test]
fn volatile_access_rejects_aggregates_and_readonly_writes() {
    let source = r"
        Pair :: struct { first: i32, second: i32 }
        access :: proc(pair: ^mut Pair, readonly: ^i32) void {
            _ = @volatileLoad(pair)
            @volatileStore(pair, Pair.{first: 1, second: 2})
            @volatileStore(readonly, 3)
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert_eq!(analyzed.diagnostics.len(), 3, "{:?}", analyzed.diagnostics);
    for diagnostic in &analyzed.diagnostics {
        assert!(
            matches!(&diagnostic.kind,
                DiagnosticKind::BuiltinArgumentExpectationMismatch { builtin, .. }
                    if builtin == "@volatileLoad" || builtin == "@volatileStore"
            ) && diagnostic.span.is_some(),
            "{diagnostic:?}"
        );
    }
}

#[test]
fn calling_a_value_or_misplacing_a_builtin_is_a_located_error() {
    let source = r#"
main :: proc() i32 {
    count :: 3
    a :: count()
    b :: i32(5)
    @export(.c, "x", main)
    c :: @atomic(i32)
    d :: @assert
    return 0
}
"#;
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
            ("cannot call a value of type `untyped int`", "count"),
            ("cannot call a value of type `type`", "i32"),
            (
                "invalid use of `@export`: is only valid as a top-level directive",
                "@export"
            ),
            (
                "invalid use of `@atomic`: is only valid where a type is expected",
                "@atomic"
            ),
            (
                "invalid use of `@assert`: must be called with its arguments in parentheses",
                "@assert"
            ),
        ]
    );
}
