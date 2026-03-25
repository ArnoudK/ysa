use std::collections::HashMap;

use ysa_diagnostics::{SourceFile, Span};
use ysa_mir::{
    BasicBlock, BasicBlockId, Constant, Local, LocalId, MirFunction, MirModule, MirStruct, Operand,
    Place, Projection, Rvalue, SourceInfo, Statement, Terminator, lower_to_mir,
};
use ysa_sema::{Type, analyze};
use ysa_syntax::parse;

use crate::{RuntimeError, RuntimeValue, run_main};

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
        "Vec2".to_string(),
        MirStruct {
            field_names: vec!["x".to_string(), "y".to_string()],
            field_types: vec![Type::I32, Type::I32],
        },
    );
    let module = MirModule {
        source_path: Some("vec2.ysa".to_string()),
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "vec2.ysa::main".to_string(),
            param_count: 0,
            locals: vec![
                Local {
                    name: "point".to_string(),
                    ty: Type::Struct("Vec2".to_string()),
                    mutable: true,
                },
                Local {
                    name: "result".to_string(),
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
                            ty: Type::Struct("Vec2".to_string()),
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
