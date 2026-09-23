use std::sync::Arc;

use ysa_diagnostics::{DiagnosticKind, SourceFile, Span};
use ysa_mir::{
    BasicBlock, BasicBlockId, CallTarget, Constant, Local, LocalId, MirFunction, MirModule,
    MirStruct, MirStructTable, Operand, Place, Projection, Rvalue, SourceInfo, Statement,
    Terminator, lower_to_mir,
};
use ysa_sema::{AggregateType, CanonicalPath, DeclId, ModuleKey, Type, analyze};
use ysa_syntax::parse;

use crate::{RuntimeError, RuntimeValue, run_main};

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

fn aggregate(name: &str) -> Type {
    Type::Aggregate(AggregateType {
        decl_id: DeclId(1),
        module_key: Some(ModuleKey::SourcePath("runtime-test".to_string().into())),
        generated_identity: None,
        name: name.into(),
    })
}

fn function_path(path: &str) -> CanonicalPath {
    let mut segments = path.split("::");
    let module = segments
        .next()
        .unwrap_or_else(|| panic!("test function path `{path}` must include a module"));
    segments.fold(
        CanonicalPath::new(ModuleKey::SourcePath(module.into())),
        |path, segment| path.child(segment),
    )
}

#[test]
fn assertion_captures_values_and_location() {
    let source = "main :: proc() i32 {\n    index : u64 = 12\n    count : u64 = 8\n    text : string = \"日本\" @assert(index + index < count, \"index must fit\")\n    return 0\n}\n";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mut mir = lower_to_mir(&analysis.module).required();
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
    assert!(report.contains(":4:26: assertion failed"), "{report}");
    assert!(report.contains("index + index < count"), "{report}");
    assert_eq!(
        report
            .lines()
            .filter(|line| line.starts_with("  index:") || line.starts_with("  count:"))
            .collect::<Vec<_>>(),
        [
            "  index: u64 = 12 (at 4:34)",
            "  index: u64 = 12 (at 4:42)",
            "  count: u64 = 8 (at 4:50)",
        ],
        "{report}"
    );
    assert!(report.contains("message: index must fit"), "{report}");
    assert!(report.contains(&format!("main at {path}:4:26")), "{report}");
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
        bump :: proc(value: ^mut i32) bool { value^ = value^ + 1 return true }
        main :: proc() i32 {
            count : mut i32 = 0
            present : ?bool = Some(true)
            @assert(present orelse bump(^count))
            @assert(bump(^count))
            return count
        }
    ";
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mut mir = lower_to_mir(&analysis.module).required();
    let path = mir
        .source_path
        .clone()
        .unwrap_or_else(|| panic!("source path missing"));
    mir.resolve_source(&path, source).required();
    assert_eq!(run_main(&mir).required(), RuntimeValue::Int(1));
}

#[test]
fn runtime_error_renders_path_line_and_column() {
    let source = SourceFile::new("demo.ysa", "main :: proc() i32 {\n    return 1 / 0\n}\n");
    let error =
        RuntimeError::divide_by_zero("/", Some("demo.ysa".to_string()), Some(Span::new(32, 33)));
    assert_eq!(
        error.render(Some(&source)),
        "demo.ysa:2:12: panic: divide by zero in `/`"
    );
}

#[test]
fn run_main_preserves_invalid_mir_source_location() {
    let source = "main :: proc() i32 {\n    value : i32 : 1\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mut mir = lower_to_mir(&analysis.module).required();
    mir.source_path = Some("malformed.ysa".to_string());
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
fn run_main_executes_checked_integer_arithmetic() {
    let source = "main :: proc() i32 {\n    value : i32 : 1 + 2\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(3)));
}

#[test]
fn run_main_resolves_address_of_allocated_slice_index() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            items :: alloc.alloc(i32, 2)
            first : ^mut i32 = ^items[0]
            first^ = 41
            value :: items[0]
            alloc.free(items)
            return value
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(41)));
}

#[test]
fn run_main_mutates_a_caller_local_through_a_procedure_pointer() {
    let source = r"
        Pair :: struct {
            left : i32,
            right : i32,
        }

        swap :: proc(pair: ^mut Pair) void {
            old :: pair^.left
            pair^.left = pair^.right
            pair^.right = old
        }

        main :: proc() i32 {
            pair : mut Pair = Pair.{ left: 10, right: 32 }
            swap(^pair)
            return pair.left
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(32)));
}

#[test]
fn analysis_rejects_a_pointer_to_a_popped_frame() {
    let source = r"
        leaked :: proc() ^mut i32 {
            value : mut i32 = 41
            return ^value
        }

        occupy_reused_slot :: proc() i32 {
            value : i32 = 7
            return value
        }

        main :: proc() i32 {
            pointer :: leaked()
            ignored :: occupy_reused_slot()
            return pointer^ + ignored
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.iter().any(|diagnostic| matches!(
            diagnostic.kind,
            DiagnosticKind::InvalidReferenceLifetime { .. }
        )),
        "{:?}",
        analysis.diagnostics
    );
}

#[test]
fn run_main_executes_ptr_cast_slice_to_unknown_length_array() {
    let source = r"
        write_first :: proc(items: [*]mut i32) void {
            items[0] = 9
        }

        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            items :: alloc.alloc(i32, 2)
            write_first(@ptrCast([*]mut i32, items))
            return items[0]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_explicit_integer_conversions() {
    let source = r"
        main :: proc() i32 {
            value : u64 = 258
            low : u8 = @truncate(u8, value)
            widened : u64 = @intCast(u64, low)
            return @intCast(i32, widened)
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(2)));
}

#[test]
fn run_main_executes_signed_truncate() {
    let source = r"
        main :: proc() i32 {
            value : u64 = 255
            low : i8 = @truncate(i8, value)
            return @intCast(i32, low)
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(-1)));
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
            alloc :: @createAlloc(.c_alloc)
            values :: alloc.alloc(i32, 1)
            values[0] = 1
            cleanup(values)
            return values[0]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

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
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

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
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(2)));
}

#[test]
fn run_main_executes_loop_defers_before_continue() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            values :: alloc.alloc(i32, 1)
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
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(7)));
}

#[test]
fn run_main_executes_mem_copy_for_matching_slices() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            src :: alloc.alloc(i32, 2)
            dst :: alloc.alloc(i32, 2)
            src[0] = 4
            src[1] = 8
            @memCopy(dst, src)
            return dst[0] + dst[1]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(12)));
}

#[test]
fn run_main_executes_mem_copy_into_larger_buffer() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            src :: alloc.alloc(i32, 2)
            dst :: alloc.alloc(i32, 4)
            src[0] = 5
            src[1] = 7
            dst[2] = 99
            @memCopy(dst, src)
            return dst[0] + dst[1] + dst[2]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(111)));
}

#[test]
fn run_main_executes_mem_copy_n_from_left() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            src :: alloc.alloc(i32, 4)
            dst :: alloc.alloc(i32, 4)
            src[0] = 2
            src[1] = 3
            src[2] = 50
            dst[2] = 9
            @memCopyN(dst, src, 2)
            return dst[0] + dst[1] + dst[2]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(14)));
}

#[test]
fn run_main_executes_slice_ranges() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            items :: alloc.alloc(i32, 4)
            items[0] = 1
            items[1] = 2
            items[2] = 3
            items[3] = 4
            middle : []i32 : items[1..3]
            tail : []i32 : items[2..]
            return middle[0] + middle[1] + tail[1]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_mem_set() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            values :: alloc.alloc(i32, 3)
            @memSet(values, 4)
            return values[0] + values[1] + values[2]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(12)));
}

#[test]
fn run_main_copies_slice_range_into_buffer() {
    let source = r"
        main :: proc() i32 {
            alloc :: @createAlloc(.c_alloc)
            src :: alloc.alloc(i32, 4)
            dst :: alloc.alloc(i32, 3)
            src[0] = 10
            src[1] = 4
            src[2] = 5
            src[3] = 6
            @memCopy(dst, src[1..])
            return dst[0] + dst[1] + dst[2]
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(15)));
}

#[test]
fn run_main_reports_checked_overflow_with_location() {
    let source = "main :: proc() i8 {\n    value : i8 : 127 + 1\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mut mir = lower_to_mir(&analysis.module).required();
    mir.source_path = Some("overflow.ysa".to_string());

    let error = run_main(&mir).required_error();
    let source_file = SourceFile::new("overflow.ysa", source);
    assert_eq!(
        error.render(Some(&source_file)),
        "overflow.ysa:2:22: panic: checked arithmetic overflow in `+`"
    );
}

#[test]
fn run_main_reports_divide_by_zero_with_location() {
    let source = "main :: proc() i32 {\n    value : i32 : 1 / 0\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mut mir = lower_to_mir(&analysis.module).required();
    mir.source_path = Some("divide.ysa".to_string());

    let error = run_main(&mir).required_error();
    let source_file = SourceFile::new("divide.ysa", source);
    assert_eq!(
        error.render(Some(&source_file)),
        "divide.ysa:2:21: panic: divide by zero in `/`"
    );
}

#[test]
fn run_main_executes_struct_aggregate_and_field_projection() {
    let module = struct_projection_test_module();
    assert_eq!(run_main(&module), Ok(RuntimeValue::Int(7)));
}

fn struct_projection_test_module() -> MirModule {
    let structs = vec2_struct_table();
    MirModule {
        source_path: Some("vec2.ysa".to_string()),
        line_starts: vec![0],
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("vec2.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![
                Local {
                    name: "point".to_string(),
                    definition_span: None,
                    ty: aggregate("Vec2"),
                    mutable: true,
                },
                Local {
                    name: "result".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                },
            ],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![
                    Statement::Assign {
                        source: SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: ysa_mir::PlaceProjections::new(),
                        },
                        value: Rvalue::AggregateStruct {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: aggregate("Vec2"),
                            fields: vec![
                                Operand::Const(Constant::Int(1)),
                                Operand::Const(Constant::Int(2)),
                            ],
                        },
                    },
                    Statement::Assign {
                        source: SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: vec![Projection::Field(1)].into(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Const(Constant::Int(7)),
                        },
                    },
                    Statement::Assign {
                        source: SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(1),
                            projections: ysa_mir::PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![Projection::Field(1)].into(),
                            }),
                        },
                    },
                ],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Copy(Place {
                        local: LocalId(1),
                        projections: ysa_mir::PlaceProjections::new(),
                    })),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    }
}

fn vec2_struct_table() -> MirStructTable {
    let mut structs = MirStructTable::new();
    structs.insert(
        ModuleKey::SourcePath("runtime-test".to_string().into()),
        DeclId(1),
        MirStruct {
            name: "Vec2".to_string(),
            kind: ysa_mir::MirAggregateKind::Struct,
            field_names: vec!["x".to_string(), "y".to_string()],
            field_types: vec![Type::I32, Type::I32],
        },
    );
    structs
}

#[test]
fn run_main_executes_source_struct_value_literals() {
    let source = r"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : Vec2 = Vec2.{
                    y: 2,
                    x: 1,
                }
                point.y = 9
                return point.y
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_match_control_flow() {
    let source = r"
            main :: proc() i32 {
                flag :: true
                match flag {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(1)));
}

#[test]
fn run_main_executes_direct_proc_calls() {
    let source = r"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                return add_one(4)
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(5)));
}

#[test]
fn run_main_executes_gc_allocations() {
    let source = r"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                single :: alloc.create(i32)
                single^ = 7
                many :: alloc.alloc(i32, 4)
                head :: many.ptr
                head[0] = 9
                match many.len {
                    4 => {
                        return single^ + head[0] + 4
                    }
                    _ => {
                        return 0
                    }
                }
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(20)));
}

#[test]
fn run_main_executes_allocator_methods_on_values() {
    let source = r#"
            std :: @import("std")

            main :: proc() i32 {
                c_alloc :: std.mem.c_allocator
                raw :: c_alloc.alloc(i32, 2)
                raw[0] = 3
                single :: c_alloc.create(i32)
                single^ = 7

                return single^ + raw[0]
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(10)));
}

#[test]
fn run_main_reports_allocator_kind_mismatch_for_runtime_allocator_value() {
    let module = MirModule {
        source_path: Some("allocator-mismatch.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("allocator-mismatch.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Eval {
                    source: SourceInfo {
                        span: Span::new(0, 0),
                    },
                    value: Rvalue::Alloc {
                        source: SourceInfo {
                            span: Span::new(0, 0),
                        },
                        allocator_value: Operand::Const(Constant::Allocator(
                            ysa_sema::AllocatorKind::C,
                        )),
                        ty: Type::Pointer {
                            pointee: Arc::new(Type::I32),
                            mutable: true,
                            gc_managed: true,
                            allocator: Some(ysa_sema::AllocatorKind::Gc),
                        },
                        element_ty: Type::I32,
                        count: Operand::Const(Constant::Int(1)),
                    },
                }],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };

    let error = run_main(&module).required_error();
    assert!(
        error
            .render(None)
            .contains("allocator `.c_alloc` cannot produce result type `pointer`"),
        "{}",
        error.render(None)
    );
}

#[test]
fn executes_an_explicit_environment_callable() {
    let parsed = parse(
        r"
            Environment :: struct { offset: i32 }
            add_offset :: proc(environment: ^mut Environment, value: i32) i32 {
                return environment^.offset + value
            }
            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                environment : mut ^mut Environment = alloc.create(Environment)
                environment^.offset = 40
                callback : proc(value: i32) i32 = @closure(add_offset, environment)
                result :: callback(2)
                alloc.free(environment)
                return result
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
            main :: proc() i32 {
                alloc :: @createAlloc(.c_alloc)
                counter :: alloc.create(Counter)
                counter^.value = 40
                adder : AnyAdder = @protocol(Adder, counter)
                result :: adder.add(2)
                alloc.free(counter)
                return result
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
    let module = MirModule {
        source_path: Some("extern-call.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("extern-call.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "result".to_string(),
                definition_span: None,
                ty: Type::I32,
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Assign {
                    source: SourceInfo {
                        span: Span::new(0, 0),
                    },
                    target: Place {
                        local: LocalId(0),
                        projections: ysa_mir::PlaceProjections::new(),
                    },
                    value: Rvalue::Call {
                        params: std::sync::Arc::from([]),
                        source: SourceInfo {
                            span: Span::new(0, 0),
                        },
                        ty: Type::I32,
                        callee: CallTarget::Extern("runtime_foreign".to_string()),
                        abi: ysa_mir::CallAbi::NativeC,
                        args: Box::new(ysa_mir::CallOperands::new()),
                        safepoint: false,
                    },
                }],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Copy(Place {
                        local: LocalId(0),
                        projections: ysa_mir::PlaceProjections::new(),
                    })),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };

    let error = run_main(&module).required_error();
    assert!(
        error
            .render(None)
            .contains("runtime cannot execute extern function `runtime_foreign`"),
        "{}",
        error.render(None)
    );
}

#[test]
fn run_main_gc_collect_reclaims_unreachable_allocations() {
    let source = r"
            main :: proc() u64 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                first := alloc.create(i32)
                second := alloc.create(i32)
                first = second
                return gc.collect()
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(2)));
}

#[test]
fn run_main_gc_collect_preserves_roots_across_calls() {
    let source = r"
            collect_inner :: proc() u64 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                first := alloc.create(i32)
                second := alloc.create(i32)
                first = second
                return gc.collect()
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                keep := gc.allocator().create(i32)
                keep^ = 41
                collected : u64 = collect_inner()
                match collected {
                    2 => {
                        return keep^ + 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_infers_gc_enabled_for_nested_gc_helpers() {
    let source = r"
            make_value :: proc() i32 {
                gc :: @createGC()
                value := gc.allocator().create(i32)
                value^ = 41
                return value^
            }

            main :: proc() i32 {
                return make_value() + 1
            }
        ";
    let parsed = parse(source);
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
fn run_main_executes_c_alloc_free() {
    let source = r#"
            std :: @import("std")

            main :: proc() i32 {
                c_alloc :: std.mem.c_allocator
                single :: c_alloc.create(i32)
                single^ = 11
                c_alloc.free(single)
                return 11
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(11)));
}

#[test]
fn run_main_executes_c_alloc_realloc() {
    let source = r#"
            std :: @import("std")

            main :: proc() i32 {
                c_alloc :: std.mem.c_allocator
                items := c_alloc.alloc(i32, 2)
                head :: items.ptr
                head[0] = 5
                items = c_alloc.realloc(items, 4)
                grown_head :: items.ptr
                return grown_head[0] + 4
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_gc_realloc() {
    let source = r"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                items := alloc.alloc(i32, 2)
                head :: items.ptr
                head[0] = 5
                items = alloc.realloc(items, 4)
                grown_head :: items.ptr
                return grown_head[0] + 4
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_reports_use_after_free_for_c_alloc_pointer() {
    let source = r#"
            std :: @import("std")

            main :: proc() i32 {
                c_alloc :: std.mem.c_allocator
                single :: c_alloc.create(i32)
                single^ = 11
                c_alloc.free(single)
                return single^
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    let error = run_main(&mir).required_error();
    assert!(
        error
            .render(None)
            .contains("runtime heap element not found (possibly freed)")
    );
}

#[test]
fn run_main_executes_inclusive_max_bound_range_once() {
    let source = r"
            main :: proc() i32 {
                start : i32 = 2147483647
                count : i32 = 0
                for start..=start |value| {
                    count = count + 1
                }
                match count {
                    1 => {
                        return 0
                    }
                    _ => {
                        return 1
                    }
                }
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(0)));
}

#[test]
fn run_main_executes_pointer_field_write() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                pair : mut Pair = Pair.{
                    left: 10,
                    right: 32,
                }
                ptr :: ^pair
                ptr^.left = ptr^.right
                return pair.left
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(32)));
}

#[test]
fn run_main_executes_nested_pointer_field_write() {
    let source = r"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                pair : mut Pair = Pair.{
                    left: 10,
                    right: 32,
                }
                ptr :: ^pair
                ptr_ptr :: ^ptr
                ptr_ptr^^.left = 77
                return pair.left
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(77)));
}

#[test]
fn run_main_executes_nested_struct_pointer_chain() {
    let source = r"
            Tail :: struct {
                value : i32,
            }

            Node :: struct {
                value : i32,
                next : ^Tail,
            }

            List :: struct {
                head : ^Node,
            }

            main :: proc() i32 {
                tail : Tail = Tail.{
                    value: 32,
                }
                head : Node = Node.{
                    value: 10,
                    next: ^tail,
                }
                list : List = List.{
                    head: ^head,
                }
                return list.head^.value + list.head^.next^.value
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_executes_option_pointer_match_chain() {
    let source = r"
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
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_executes_tag_constructor_and_match() {
    let source = r"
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
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(7)));
}

#[test]
fn run_main_executes_tag_constructor_with_struct_payload() {
    let source = r"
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
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(32)));
}

#[test]
fn run_main_executes_empty_tag_variant() {
    let source = r"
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
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(0)));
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
    let parsed = parse(&source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mut mir = lower_to_mir(&analysis.module).required();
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
