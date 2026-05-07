use std::{collections::HashMap, sync::Arc};

use ysa_diagnostics::{SourceFile, Span};
use ysa_mir::{
    BasicBlock, BasicBlockId, Constant, Local, LocalId, MirFunction, MirModule, MirStruct, Operand,
    Place, Projection, Rvalue, SourceInfo, Statement, Terminator, lower_to_mir,
};
use ysa_sema::{AggregateType, DeclId, ModuleKey, Type, analyze};
use ysa_syntax::parse;

use crate::{RuntimeError, RuntimeValue, run_main};

fn aggregate(name: &str) -> Type {
    Type::Aggregate(AggregateType {
        decl_id: DeclId(1),
        module_key: Some(ModuleKey::SourcePath("runtime-test".to_string())),
        name: name.to_string(),
    })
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
fn run_main_executes_checked_integer_arithmetic() {
    let source = "main :: proc() i32 {\n    value : i32 : 1 + 2\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(3)));
}

#[test]
fn run_main_reports_checked_overflow_with_location() {
    let source = "main :: proc() i8 {\n    value : i8 : 127 + 1\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mut mir = lower_to_mir(&analysis.module);
    mir.source_path = Some("overflow.ysa".to_string());

    let error = run_main(&mir).unwrap_err();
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
    let mut mir = lower_to_mir(&analysis.module);
    mir.source_path = Some("divide.ysa".to_string());

    let error = run_main(&mir).unwrap_err();
    let source_file = SourceFile::new("divide.ysa", source);
    assert_eq!(
        error.render(Some(&source_file)),
        "divide.ysa:2:21: panic: divide by zero in `/`"
    );
}

#[test]
fn run_main_executes_struct_aggregate_and_field_projection() {
    let mut structs = HashMap::new();
    structs.insert(
        (ModuleKey::SourcePath("runtime-test".to_string()), DeclId(1)),
        MirStruct {
            name: "Vec2".to_string(),
            kind: ysa_mir::MirAggregateKind::Struct,
            field_names: vec!["x".to_string(), "y".to_string()],
            field_types: vec![Type::I32, Type::I32],
        },
    );
    let module = MirModule {
        source_path: Some("vec2.ysa".to_string()),
        line_starts: vec![0],
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "vec2.ysa::main".to_string(),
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
                            projections: Vec::new(),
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
                            projections: vec![Projection::Field(1)],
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
                            projections: Vec::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![Projection::Field(1)],
                            }),
                        },
                    },
                ],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Copy(Place {
                        local: LocalId(1),
                        projections: Vec::new(),
                    })),
                },
            }],
            return_type: Type::I32,
        }],
    };

    assert_eq!(run_main(&module), Ok(RuntimeValue::Int(7)));
}

#[test]
fn run_main_executes_source_struct_value_literals() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_match_control_flow() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(1)));
}

#[test]
fn run_main_executes_direct_proc_calls() {
    let source = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                return add_one(4)
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(5)));
}

#[test]
fn run_main_executes_gc_allocations() {
    let source = r#"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                single :: alloc.create(i32)
                single^ = 7
                many :: alloc.alloc(i32, 4)
                head :: many.ptr
                head^ = 9
                match many.len {
                    4 => {
                        return single^ + head^ + 4
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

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
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(10)));
}

#[test]
fn run_main_reports_allocator_kind_mismatch_for_runtime_allocator_value() {
    let module = MirModule {
        source_path: Some("allocator-mismatch.ysa".to_string()),
        line_starts: vec![0],
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "allocator-mismatch.ysa::main".to_string(),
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
                        allocator_value: Operand::Const(Constant::Allocator(ysa_sema::AllocatorKind::C)),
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
    };

    let error = run_main(&module).unwrap_err();
    assert!(
        error
            .render(None)
            .contains("allocator `.c_alloc` cannot produce result type `pointer`"),
        "{}",
        error.render(None)
    );
}

#[test]
fn run_main_gc_collect_reclaims_unreachable_allocations() {
    let source = r#"
            main :: proc() usize {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                first := alloc.create(i32)
                second := alloc.create(i32)
                first = second
                return gc.collect()
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(1)));
}

#[test]
fn run_main_gc_collect_preserves_roots_across_calls() {
    let source = r#"
            collect_inner :: proc() usize {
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
                collected : usize = collect_inner()
                match collected {
                    1 => {
                        return keep^ + 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_infers_gc_enabled_for_nested_gc_helpers() {
    let source = r#"
            make_value :: proc() ^mut i32 {
                gc :: @createGC()
                value := gc.allocator().create(i32)
                value^ = 41
                return value
            }

            main :: proc() i32 {
                value := make_value()
                return value^ + 1
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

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
    let mir = lower_to_mir(&analysis.module);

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
                head^ = 5
                items = c_alloc.realloc(items, 4)
                grown_head :: items.ptr
                return grown_head^ + 4
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(9)));
}

#[test]
fn run_main_executes_gc_realloc() {
    let source = r#"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                items := alloc.alloc(i32, 2)
                head :: items.ptr
                head^ = 5
                items = alloc.realloc(items, 4)
                grown_head :: items.ptr
                return grown_head^ + 4
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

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
    let mir = lower_to_mir(&analysis.module);

    let error = run_main(&mir).unwrap_err();
    assert!(error
        .render(None)
        .contains("runtime heap element not found (possibly freed)"));
}

#[test]
fn run_main_executes_inclusive_max_bound_range_once() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(0)));
}

#[test]
fn run_main_executes_pointer_field_write() {
    let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                pair : Pair = Pair.{
                    left: 10,
                    right: 32,
                }
                ptr :: ^pair
                ptr^.left = ptr^.right
                return pair.left
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(32)));
}

#[test]
fn run_main_executes_nested_pointer_field_write() {
    let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            main :: proc() i32 {
                pair : Pair = Pair.{
                    left: 10,
                    right: 32,
                }
                ptr :: ^pair
                ptr_ptr :: ^ptr
                ptr_ptr^^.left = 77
                return pair.left
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(77)));
}

#[test]
fn run_main_executes_nested_struct_pointer_chain() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_executes_option_pointer_match_chain() {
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
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(42)));
}

#[test]
fn run_main_executes_tag_constructor_and_match() {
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
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(7)));
}

#[test]
fn run_main_executes_tag_constructor_with_struct_payload() {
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
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(32)));
}

#[test]
fn run_main_executes_empty_tag_variant() {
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
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);

    assert_eq!(run_main(&mir), Ok(RuntimeValue::Int(0)));
}
