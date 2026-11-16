use super::Required;
use crate::{CompareOp, Rvalue, Statement, Terminator, lower_to_mir};
use ysa_sema::analyze;
use ysa_syntax::parse;

#[test]
fn lowers_noreturn_asm_to_an_unreachable_terminator() {
    let source = r#"
        main :: proc() i64 {
            @asm(
                ["ud2"],
                [
                ],
                [],
                [.noreturn],
            )
        }
    "#;
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let block = &mir.functions[0].blocks[0];
    match &block.terminator {
        Terminator::Unreachable { .. } => {}
        other => panic!("noreturn asm must terminate its block, got {other:?}"),
    }
    match &block.statements[..] {
        [crate::Statement::Asm { noreturn: true, .. }] => {}
        other => panic!("expected a single asm statement, got {other:?}"),
    }
}
#[test]
fn does_not_emit_join_block_when_all_match_arms_return() {
    let source = r#"
        main :: proc() i32 {
            value :: "yes"
            match value {
                "yes" => {
                    return 7
                }
                _ => {
                    return 0
                }
            }
        }
    "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert!(
        mir.functions[0]
            .blocks
            .iter()
            .all(|block| !matches!(block.terminator, Terminator::Return { value: None, .. }))
    );
}

#[test]
fn lowers_integer_match_ranges_to_ordered_comparisons() {
    let source = r"
        main :: proc(value: i32) i32 {
            match value {
                1..<4 => { return 1 }
                4..=8 => { return 2 }
                _ => { return 0 }
            }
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
    let comparisons = function
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Compare { .. },
                    ..
                }
            )
        })
        .count();
    assert_eq!(comparisons, 4);
}

#[test]
fn lowers_for_slice_to_index_and_element_access() {
    let source = r"
        main :: proc(args: []string) u64 {
            count : u64 = 0
            for args |index, item| {
                count = index + 1
            }
            return count
        }
    ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let function = &mir.functions[0];

    assert_eq!(function.blocks.len(), 5);
    assert!(function.blocks.iter().any(|block| {
        block.statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::SliceIndex { .. },
                    ..
                }
            )
        })
    }));
}

#[test]
fn lowers_inclusive_for_range_without_unconditional_terminal_increment() {
    let source = r"
        main :: proc() u8 {
            start : u8 = 255
            seen : bool = false
            for start..=start |value| {
                seen = true
            }
            match seen {
                true => {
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
    let function = &mir.functions[0];

    assert!(function.blocks.iter().any(|block| {
        matches!(
            block.terminator,
            Terminator::Switch {
                otherwise: Some(_),
                ..
            }
        ) && block.statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Compare {
                        op: CompareOp::Lt,
                        ..
                    },
                    ..
                }
            )
        })
    }));
}
