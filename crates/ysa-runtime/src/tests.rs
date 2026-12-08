use std::sync::Arc;

use ysa_diagnostics::{SourceFile, Span};
use ysa_mir::{LocalId, MirModule, Statement, lower_to_mir};
use ysa_sema::{Type, analyze};
use ysa_syntax::parse;

use crate::{RuntimeValue, run_main};

trait Required<T> {
    fn required(self) -> T;
}

impl<T, E: std::fmt::Debug> Required<T> for Result<T, E> {
    fn required(self) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("test operation failed: {error:?}"),
        }
    }
}

trait RequiredError<E> {
    fn required_error(self) -> E;
}

impl<T, E> RequiredError<E> for Result<T, E> {
    fn required_error(self) -> E {
        let Err(error) = self else {
            panic!("expected runtime execution error");
        };
        error
    }
}

fn checked_mir(source: &str) -> MirModule {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    lower_to_mir(&analysis.module).required()
}

#[test]
fn type_trace_metadata_retains_its_element_type() {
    let source = "main :: proc() [*]u8 { return @typeTrace(?^mut i32) }";
    let mir = checked_mir(source);
    let value = run_main(&mir).required();
    let RuntimeValue::Pointer(crate::RuntimePointer::TypeTrace(element)) = value else {
        panic!("type metadata did not preserve its visitor entry point");
    };
    assert!(matches!(element.as_ref(), Type::Option(inner)
        if matches!(inner.as_ref(), Type::Pointer { pointee, .. } if pointee.as_ref() == &Type::I32)));
}

#[test]
fn assertion_captures_values_and_location() {
    let source = "main :: proc() i32 {\n    index : u64 = 12\n    count : u64 = 8\n    match \"日本\" { _ => { @assert(index + index < count, \"index must fit\") } }\n    return 0\n}\n";
    let mut mir = checked_mir(source);
    let unresolved = run_main(&mir).required_error();
    assert!(
        unresolved
            .render(None)
            .contains("assertion source metadata is unresolved")
    );
    assert_eq!(
        unresolved.span,
        Some(Span::new(
            source
                .find("@assert")
                .unwrap_or_else(|| panic!("assertion missing")),
            source
                .find("@assert")
                .unwrap_or_else(|| panic!("assertion missing"))
                + "@assert(index + index < count, \"index must fit\")".len()
        ))
    );
    let path = mir
        .source_path
        .clone()
        .unwrap_or_else(|| panic!("source path missing"));
    mir.resolve_source(&path, source).required();
    let report = run_main(&mir).required_error().render(None);
    assert!(report.contains(":4:25: assertion failed"), "{report}");
    assert!(report.contains("index + index < count"), "{report}");
    assert_eq!(
        report
            .lines()
            .filter(|line| line.starts_with("  index:") || line.starts_with("  count:"))
            .collect::<Vec<_>>(),
        [
            "  index: u64 = 12 (at 4:33)",
            "  index: u64 = 12 (at 4:41)",
            "  count: u64 = 8 (at 4:49)",
        ],
        "{report}"
    );
    assert!(report.contains("message: index must fit"), "{report}");
    assert!(report.contains(&format!("main at {path}:4:25")), "{report}");
    for (source, expected) in [
        (None, "assertion stack source metadata is unresolved"),
        (
            Some(Arc::new(SourceFile::new(&path, ""))),
            "assertion stack location lies outside the source",
        ),
    ] {
        mir.functions[0].source = source;
        let error = run_main(&mir).required_error();
        assert!(error.render(None).contains(expected), "{error:?}");
        assert_eq!(error.source_path.as_deref(), Some(path.as_str()));
        assert!(error.span.is_some());
    }
}

#[test]
fn assertion_preserves_lazy_orelse_and_single_evaluation() {
    let source = r"
        bump :: proc(value: ^mut i32) bool {
            value^ = value^ + 1
            return true
        }
        main :: proc() i32 {
            count : mut i32 = 0
            present : ?bool = Some(true)
            @assert(present orelse bump(^count))
            @assert(bump(^count))
            return count
        }
    ";
    let mut mir = checked_mir(source);
    let path = mir
        .source_path
        .clone()
        .unwrap_or_else(|| panic!("source path missing"));
    mir.resolve_source(&path, source).required();
    assert_eq!(run_main(&mir).required(), RuntimeValue::Int(1));
}

#[test]
fn run_main_preserves_invalid_mir_source_location() {
    let source = "main :: proc() i32 {\n    value : i32 : 1\n    return value\n}\n";
    let mut mir = checked_mir(source);
    mir.source_path = Some("malformed.ysa".to_string());
    mir.functions[0].source = Some(std::sync::Arc::new(SourceFile::new(
        "malformed.ysa",
        source,
    )));
    let statement = &mut mir.functions[0].blocks[0].statements[0];
    let Statement::Assign { source, target, .. } = statement else {
        panic!("expected assignment in malformed MIR regression fixture");
    };
    let expected_span = source.span;
    target.local = LocalId(u32::MAX);

    let error = run_main(&mir).required_error();
    assert_eq!(error.source_path.as_deref(), Some("malformed.ysa"));
    assert_eq!(error.span, Some(expected_span));
    assert!(
        error
            .render(None)
            .contains("local 4294967295 does not exist")
    );
}

#[test]
fn run_main_executes_explicit_integer_conversions() {
    for (body, expected) in [
        (
            "value : u64 = 258
             low : u8 = @truncate(u8, value)
             widened : u64 = @intCast(u64, low)
             return @intCast(i32, widened)",
            2,
        ),
        (
            "value : u64 = 255
             low : i8 = @truncate(i8, value)
             return @intCast(i32, low)",
            -1,
        ),
    ] {
        let source = format!("main :: proc() i32 {{ {body} }}");
        let analysis = analyze(&parse(&source).module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(expected)));
    }

    let source = "main :: proc() i64 {
        one : u64 = 1
        high :: one bShl @intCast(u64, 63)
        return @intCast(i64, high)
    }";
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let error = run_main(&mir).required_error();
    assert!(
        error.render(None).contains("@intCast value out of range"),
        "{error:?}"
    );
    assert!(error.span.is_some());
}

#[test]
fn run_main_traps_float_to_integer_conversions_outside_the_target() {
    for (float, value, integer) in [
        ("f64", "256.0", "u8"),
        ("f64", "-1.0", "u8"),
        ("f32", "2147483648.0", "i32"),
        ("f32", "-32769.0", "i16"),
        ("f64", "0.0", "i64"),
    ] {
        let source = format!(
            "convert :: proc(value: {float}, scale: {float}) {integer} {{
                return @intFromFloat({integer}, value /. scale)
            }}
            main :: proc() i32 {{
                scale : {float} = {scale}
                converted :: convert({value}, scale)
                return 0
            }}",
            scale = if value == "0.0" { "0.0" } else { "1.0" },
        );
        let analysis = analyze(&parse(&source).module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let error = run_main(&mir).required_error();
        assert!(
            error
                .render(None)
                .contains("@intFromFloat value out of range"),
            "{float} {value} to {integer}: {error:?}"
        );
        assert!(error.span.is_some());
    }
}

#[test]
fn run_main_executes_defers_in_lifo_order() {
    let source = r"
        cleanup :: proc(values: []mut i32) void {
            defer {
                values[0] = 11
            }
            defer {
                values[0] = 10
            }
        }

        main :: proc() i32 {
            values_storage : mut [1]i32 = @splat([1]i32, 0)
            values :: @sliceFromPtr(@ptrCast([*]mut i32, ^values_storage[0]), 1)
            values[0] = 1
            cleanup(values)
            return values[0]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(11)));
}

#[test]
fn run_main_captures_return_value_before_defers() {
    let source = r"
        main :: proc() i32 {
            value : mut i32 = 3
            defer {
                value = 9
            }
            return value
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(3)));
}

#[test]
fn run_main_executes_break_and_continue() {
    let source = r"
        main :: proc() i32 {
            result : mut i64 = 0
            for 0..<5 |index| {
                match index == 1 {
                    true => {
                        continue
                    }
                    false => {}
                }
                match index == 3 {
                    true => {
                        break
                    }
                    false => {}
                }
                result = index
            }
            return @intCast(i32, result)
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(2)));
}

#[test]
fn run_main_executes_loop_defers_before_continue() {
    let source = r"
        main :: proc() i32 {
            values_storage : mut [1]i32 = @splat([1]i32, 0)
            values :: @sliceFromPtr(@ptrCast([*]mut i32, ^values_storage[0]), 1)
            values[0] = 0
            for 0..<1 |index| {
                defer {
                    values[0] = 7
                }
                continue
            }
            return values[0]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(7)));
}

#[test]
fn run_main_executes_mem_copy_into_larger_buffer() {
    let source = r"
        main :: proc() i32 {
            src_storage : mut [2]i32 = @splat([2]i32, 0)
            src :: @sliceFromPtr(@ptrCast([*]mut i32, ^src_storage[0]), 2)
            dst_storage : mut [4]i32 = @splat([4]i32, 0)
            dst :: @sliceFromPtr(@ptrCast([*]mut i32, ^dst_storage[0]), 4)
            src[0] = 5
            src[1] = 7
            dst[2] = 99
            @memCopy(dst, src)
            return dst[0] + dst[1] + dst[2]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(111)));
}

#[test]
fn run_main_executes_mem_copy_n_from_left() {
    let source = r"
        main :: proc() i32 {
            src_storage : mut [4]i32 = @splat([4]i32, 0)
            src :: @sliceFromPtr(@ptrCast([*]mut i32, ^src_storage[0]), 4)
            dst_storage : mut [4]i32 = @splat([4]i32, 0)
            dst :: @sliceFromPtr(@ptrCast([*]mut i32, ^dst_storage[0]), 4)
            src[0] = 2
            src[1] = 3
            src[2] = 50
            dst[2] = 9
            @memCopyN(dst, src, 2)
            return dst[0] + dst[1] + dst[2]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(14)));
}

#[test]
fn run_main_executes_slice_ranges() {
    let source = r"
        main :: proc() i32 {
            items_storage : mut [4]i32 = @splat([4]i32, 0)
            items :: @sliceFromPtr(@ptrCast([*]mut i32, ^items_storage[0]), 4)
            items[0] = 1
            items[1] = 2
            items[2] = 3
            items[3] = 4
            middle : []i32 : items[1..3]
            tail : []i32 : items[2..]
            return middle[0] + middle[1] + tail[1]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_mem_set() {
    let source = r"
        main :: proc() i32 {
            values_storage : mut [3]i32 = @splat([3]i32, 0)
            values :: @sliceFromPtr(@ptrCast([*]mut i32, ^values_storage[0]), 3)
            @memSet(values, 4)
            return values[0] + values[1] + values[2]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(12)));
}

#[test]
fn run_main_copies_slice_range_into_buffer() {
    let source = r"
        main :: proc() i32 {
            src_storage : mut [4]i32 = @splat([4]i32, 0)
            src :: @sliceFromPtr(@ptrCast([*]mut i32, ^src_storage[0]), 4)
            dst_storage : mut [3]i32 = @splat([3]i32, 0)
            dst :: @sliceFromPtr(@ptrCast([*]mut i32, ^dst_storage[0]), 3)
            src[0] = 10
            src[1] = 4
            src[2] = 5
            src[3] = 6
            @memCopy(dst, src[1..])
            return dst[0] + dst[1] + dst[2]
        }
    ";
    let mir = checked_mir(source);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(15)));
}

#[test]
fn executes_an_explicit_environment_callable() {
    let parsed = parse(
        r"
            Environment :: struct { offset: i32 }
            add_offset :: proc(environment: ^mut Environment, value: i32) i32 {
                return environment^.offset + value
            }
            invoke :: proc(environment: ^mut Environment) i32 {
                callback : proc(value: i32) i32 = @closure(add_offset, environment)
                return callback(2)
            }
            main :: proc() i32 {
                environment_storage : mut Environment = Environment.{ offset: 40 }
                return invoke(^environment_storage)
            }
        ",
    );
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn executes_an_explicit_dynamic_protocol_object() {
    let parsed = parse(
        r"
            Adder :: protocol {
                add :: proc(self: ^mut Self, amount: i32) i32
            }
            AnyAdder :: @protocol(Adder)
            Counter :: struct {
                value : mut i32,
                add :: proc(self: ^mut Counter, amount: i32) i32 {
                    self^.value = self^.value + amount
                    return self^.value
                }
            }
            invoke :: proc(counter: ^mut Counter) i32 {
                adder : AnyAdder = @protocol(Adder, counter)
                return adder.add(2)
            }
            main :: proc() i32 {
                counter : mut Counter = Counter.{ value: 40 }
                return invoke(^counter)
            }
        ",
    );
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_errors_on_extern_call() {
    let mir = checked_mir(
        r#"
        foreign :: @extern(.c, "runtime_foreign", proc() i32)
        main :: proc() i32 { return foreign() }
    "#,
    );
    let error = run_main(&mir).required_error();
    assert!(
        error
            .render(None)
            .contains("runtime cannot execute extern function `runtime_foreign`"),
        "{error:?}"
    );
    assert!(error.span.is_some());
}

#[test]
fn assertion_formats_bounded_values_in_the_interpreter() {
    let source = r#"
        inspect :: proc(text: string, values: [10]i32, nested: ???i32) bool { return false }
        main :: proc() i32 {
            text : string = "LONG_TEXT"
            values : [10]i32 = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
            number : i32 = 7
            nested : ???i32 = Some(Some(Some(number)))
            @assert(inspect(text, values, nested))
            return 0
        }
    "#
    .replace("LONG_TEXT", &"x".repeat(129));
    let mut mir = checked_mir(&source);
    let path = mir
        .source_path
        .clone()
        .unwrap_or_else(|| panic!("missing source path"));
    mir.resolve_source(&path, &source).required();
    let report = run_main(&mir).required_error().render(None);
    assert!(
        report.contains(&format!("\"{}<truncated>\"", "x".repeat(128))),
        "{report}"
    );
    assert!(
        report.contains("[0, 1, 2, 3, 4, 5, 6, 7, <truncated>]"),
        "{report}"
    );
    assert!(
        report.contains("Some(Some(Some(<depth limit>)))"),
        "{report}"
    );
}

#[test]
fn pointer_backed_views_check_borrowed_storage_bounds_at_the_source() {
    for (storage, pointer, length) in [
        (
            "data : mut [2]u8 = @splat([2]u8, 0)",
            "@ptrCast([*]mut u8, ^data[0])",
            3,
        ),
        ("data : mut u8 = 0", "@ptrCast([*]mut u8, ^data)", 2),
        ("data :: \"ysa\"", "@ptrCast([*]u8, data.ptr)", 4),
        ("", "@null([*]u8)", 1),
    ] {
        let source = format!(
            "main :: proc() i32 {{\n    {storage}\n    _ = @sliceFromPtr({pointer}, {length})\n    return 0\n}}"
        );
        let mir = checked_mir(&source);
        let error = run_main(&mir).required_error();
        assert!(error.span.is_some(), "{pointer}: {error:?}");
        assert!(
            error
                .render(None)
                .contains("slice length exceeds its allocation"),
            "{pointer}: {error:?}"
        );
    }
}
#[test]
fn runtime_arithmetic_errors_retain_source_locations() {
    for (ty, value, operation, message) in [
        ("i8", "127", "+ 1", "checked arithmetic overflow in `+`"),
        ("i32", "1", "/ 0", "divide by zero in `/`"),
    ] {
        let source = format!(
            "check :: proc(value: {ty}) {ty} {{\n    return value {operation}\n}}\nmain :: proc() {ty} {{ return check({value}) }}"
        );
        let mut mir = checked_mir(&source);
        for function in &mut mir.functions {
            function.source = Some(Arc::new(SourceFile::new("runtime-error.ysa", &source)));
        }

        let error = run_main(&mir).required_error();
        let file = SourceFile::new("runtime-error.ysa", &source);
        assert_eq!(
            error.render(Some(&file)),
            format!("runtime-error.ysa:2:18: panic: {message}")
        );
    }
}

#[test]
fn negating_the_smallest_signed_integer_traps_at_the_minus() {
    let source = "check :: proc(value: i8) i8 {\n    return -value\n}\nmain :: proc() i8 { return check(-128) }";
    let mut mir = checked_mir(source);
    for function in &mut mir.functions {
        function.source = Some(Arc::new(SourceFile::new("negate.ysa", source)));
    }
    let error = run_main(&mir).required_error();
    let file = SourceFile::new("negate.ysa", source);
    assert_eq!(
        error.render(Some(&file)),
        "negate.ysa:2:12: panic: checked arithmetic overflow in `-`"
    );
}

#[test]
fn interpreter_limits_report_locations_instead_of_hanging_or_overflowing_the_stack() {
    for (source, config, message) in [
        (
            "main :: proc() { while true {} }",
            crate::RuntimeConfig {
                max_steps: 20,
                ..crate::RuntimeConfig::default()
            },
            "step limit",
        ),
        (
            "again :: proc() { again() }\nmain :: proc() { again() }",
            crate::RuntimeConfig {
                max_call_depth: 4,
                ..crate::RuntimeConfig::default()
            },
            "call-depth limit",
        ),
    ] {
        let mir = checked_mir(source);
        let error = crate::run_main_with_config(&mir, config).required_error();
        assert!(error.render(None).contains(message), "{error:?}");
        assert!(error.span.is_some());
        assert!(error.source_path.is_some());
    }
}

#[test]
fn imported_runtime_traps_use_the_callee_source_path() {
    let source = "divide :: proc(value: i32) i32 { return value / 0 }\nmain :: proc() i32 { return divide(1) }";
    let mut mir = checked_mir(source);
    mir.functions[0].source = Some(std::sync::Arc::new(SourceFile::new("imported.ysa", source)));
    let error = run_main(&mir).required_error();
    assert_eq!(error.source_path.as_deref(), Some("imported.ysa"));
    assert!(error.span.is_some());
}

#[test]
fn interpreter_entry_uses_the_root_canonical_main() {
    let mut mir = checked_mir("main :: proc() i32 { return 7 }");
    mir.source_path = Some("root.ysa".into());
    mir.functions[0].canonical_path =
        ysa_sema::CanonicalPath::new(ysa_sema::ModuleKey::SourcePath("root.ysa".into()))
            .child("main");
    let mut dependency = mir.functions[0].clone();
    dependency.canonical_path =
        ysa_sema::CanonicalPath::new(ysa_sema::ModuleKey::SourcePath("dependency.ysa".into()))
            .child("main");
    let ysa_mir::Terminator::Return { value, .. } = &mut dependency.blocks[0].terminator else {
        panic!("fixture must return an integer");
    };
    *value = Some(ysa_mir::Operand::Const(ysa_mir::Constant::Int(9)));
    mir.functions.insert(0, dependency);
    assert_eq!(run_main(&mir).required(), RuntimeValue::Int(7));
}
