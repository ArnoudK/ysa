use super::Required;
use crate::{Constant, Operand, Place, Projection, Rvalue, Statement, Terminator, lower_to_mir};
use std::fmt::Write as _;
use ysa_sema::{Type, analyze};
use ysa_syntax::parse;

#[test]
fn lowers_struct_field_accesses_to_projected_places() {
    let source = r"
        Vec2 :: struct {
            x : i64,
            y : i64,
        }

        main :: proc(input: mut Vec2) i64 {
            point : Vec2 = input
            value :: point.x
            point.x = value
            return value
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let block = &mir.functions[0].blocks[0];

    let Statement::Assign { value, .. } = &block.statements[1] else {
        panic!("expected value binding assignment");
    };
    let Rvalue::Use {
        operand: Operand::Copy(place),
        ..
    } = value
    else {
        panic!("expected projected copy operand");
    };
    assert_eq!(place.projections.as_slice(), &[Projection::Field(0)]);

    let Statement::Assign { target, .. } = &block.statements[2] else {
        panic!("expected field assignment");
    };
    assert_eq!(target.projections.as_slice(), &[Projection::Field(0)]);
}

#[test]
fn lowers_typed_struct_value_literals_to_aggregate_rvalues() {
    let source = r"
        Vec2 :: struct {
            x : i32,
            y : i32,
        }

        main :: proc() i32 {
            point : Vec2 : Vec2.{
                y: 2,
                x: 1,
            }
            return point.y
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let block = &mir.functions[0].blocks[0];

    let Statement::Assign { value, .. } = &block.statements[0] else {
        panic!("expected point binding assignment");
    };
    let Rvalue::AggregateStruct { fields, .. } = value else {
        panic!("expected aggregate struct rvalue");
    };
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0], Operand::Const(crate::Constant::Int(1)));
    assert_eq!(fields[1], Operand::Const(crate::Constant::Int(2)));
}

#[test]
fn lowers_option_match_to_tag_switch_and_payload_binding() {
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
                    return node^.value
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
    let function = &mir.functions[0];

    assert!([true, false].into_iter().all(|expected| {
        function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(expected))
            )
        })
    }));
    assert!(function.blocks.iter().any(|block| {
        block.statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Use {
                        operand: Operand::Copy(Place {
                            projections,
                            ..
                        }),
                        ..
                    },
                    ..
                } if projections.last() == Some(&Projection::Field(1))
            )
        })
    }));
}

#[test]
fn lowers_tag_constructor_and_match() {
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
    let function = &mir.functions[0];

    assert!(matches!(
        function.blocks[0].statements[0],
        Statement::Assign {
            value: Rvalue::Variant {
                variant_index: 0,
                ..
            },
            ..
        }
    ));
    assert!(
        [0, 1]
            .into_iter()
            .all(|expected| function.blocks.iter().any(|block| {
                matches!(
                    block.terminator,
                    Terminator::Switch {
                        ref arms,
                        otherwise: Some(_),
                        ..
                    } if arms.iter().any(|(constant, _)| *constant == Constant::Int(expected))
                )
            }))
    );
}

#[test]
fn lowers_tag_constructor_with_struct_payload() {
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
    let function = &mir.functions[0];

    assert!(function.blocks.iter().any(|block| {
        block.statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Variant {
                        variant_index: 0,
                        ..
                    },
                    ..
                }
            )
        })
    }));
}

#[test]
fn lowers_empty_tag_variant() {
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
    let function = &mir.functions[0];

    assert!(function.blocks.iter().any(|block| {
        block.statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Variant {
                        variant_index: 0,
                        payload: None,
                        ..
                    },
                    ..
                }
            )
        })
    }));
}

#[test]
fn lowers_error_union_match_binding() {
    let source = r"
        MyError :: error {
            not_found,
        }

        parse :: proc(flag: bool) MyError!i32 {
            match flag {
                true => {
                    return 7
                }
                false => {
                    return MyError.not_found
                }
            }
        }

        main :: proc() i32 {
            result : MyError!i32 = parse(false)
            match result {
                .err |err| => {
                    match err {
                        .not_found => {
                            return 42
                        }
                    }
                }
                .ok |value| => {
                    return value
                }
            }
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let function = &mir.functions[1];

    assert!(function.locals.iter().any(|local| local.name == "err"));
    assert!([false, true].into_iter().all(|expected| {
        function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(expected))
            )
        })
    }));
}

#[test]
fn widens_large_tag_discriminants() {
    let mut source = String::from("Big :: tag {\n");
    for index in 0..260 {
        assert!(
            writeln!(source, "    v{index} : void,").is_ok(),
            "writing to a String unexpectedly failed"
        );
    }
    source.push_str("}\n");

    let parsed = parse(&source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let Some(big) = mir.structs.values().find(|shape| shape.name == "Big") else {
        panic!("expected Big MIR shape");
    };
    assert_eq!(big.field_types[0], Type::U16);
}

#[test]
fn lowers_slice_index_expressions_to_slice_index_rvalues() {
    let source = r"
        main :: proc(items: []i32) i32 {
            value :: items[0]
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
    let function = &mir.functions[0];
    assert!(function.blocks[0].statements.iter().any(|statement| {
        matches!(
            statement,
            Statement::Assign {
                value: Rvalue::SliceIndex { .. },
                ..
            }
        )
    }));
}

#[test]
fn lowers_slice_index_assignment_targets_to_index_projections() {
    let source = r"
        main :: proc(items: []mut i32) void {
            items[0] = 7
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
    let function = &mir.functions[0];
    assert!(function.blocks[0].statements.iter().any(|statement| {
        matches!(
            statement,
            Statement::Assign {
                target: Place { projections, .. },
                ..
            } if matches!(projections.as_slice(), [Projection::Index(_)])
        )
    }));
}

#[test]
fn lowers_address_of_slice_index_places_to_index_projections() {
    let source = r"
        main :: proc(items: []mut i32) ^mut i32 {
            return ^items[0]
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
    let function = &mir.functions[0];
    assert!(function.blocks[0].statements.iter().any(|statement| {
        matches!(
            statement,
            Statement::Assign {
                value: Rvalue::AddressOf {
                    place: Place { projections, .. },
                    ..
                },
                ..
            } if matches!(projections.as_slice(), [Projection::Index(_)])
        )
    }));
}

#[test]
fn lowers_logical_not_rvalues() {
    let source = r"
        main :: proc() bool {
            value :: not false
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
    let function = &mir.functions[0];
    assert!(function.blocks[0].statements.iter().any(|statement| {
        matches!(
            statement,
            Statement::Assign {
                value: Rvalue::Not { .. },
                ..
            }
        )
    }));
}
