use ysa_diagnostics::Span;
use ysa_sema::{CanonicalPath, ModuleKey, RecursionContract, Type};

use super::FunctionLiveness;
use crate::{
    BasicBlock, BasicBlockId, Constant, Local, LocalId, MirAsmDirection, MirAsmOperand,
    MirFunction, Operand, Place, PlaceIndex, PlaceProjections, Projection, Rvalue, SourceInfo,
    Statement, Terminator,
};

const SOURCE: SourceInfo = SourceInfo {
    span: Span { start: 0, end: 1 },
};

fn place(local: u32) -> Place {
    Place {
        local: LocalId(local),
        projections: PlaceProjections::new(),
    }
}

fn copy(local: u32) -> Operand {
    Operand::Copy(place(local))
}

fn assign(target: u32, operand: Operand) -> Statement {
    Statement::Assign {
        source: SOURCE,
        target: place(target),
        value: Rvalue::Use {
            source: SOURCE,
            ty: Type::I32,
            operand,
        },
    }
}

fn function(locals: u32, blocks: Vec<BasicBlock>) -> MirFunction {
    MirFunction {
        name: "test".into(),
        canonical_path: CanonicalPath::new(ModuleKey::SourcePath("liveness.ysa".into()))
            .child("test"),
        source: None,
        export: None,
        gc_enabled: false,
        param_count: 0,
        locals: (0..locals)
            .map(|index| Local {
                name: index.to_string(),
                definition_span: None,
                ty: Type::I32,
                mutable: true,
            })
            .collect(),
        blocks,
        return_type: Type::I32,
    }
}

fn returned(value: Operand) -> Terminator {
    Terminator::Return {
        source: Some(SOURCE),
        value: Some(value),
    }
}

#[test]
fn propagates_loop_and_branch_uses_across_word_boundaries() {
    let function = function(
        130,
        vec![
            BasicBlock {
                id: BasicBlockId(0),
                statements: vec![assign(64, Operand::Const(Constant::Int(1)))],
                terminator: Terminator::Goto {
                    source: SOURCE,
                    target: BasicBlockId(1),
                },
            },
            BasicBlock {
                id: BasicBlockId(1),
                statements: vec![],
                terminator: Terminator::Switch {
                    source: SOURCE,
                    discr: copy(63),
                    arms: vec![(Constant::Int(0), BasicBlockId(2))],
                    otherwise: Some(BasicBlockId(3)),
                },
            },
            BasicBlock {
                id: BasicBlockId(2),
                statements: vec![assign(64, copy(129))],
                terminator: Terminator::Goto {
                    source: SOURCE,
                    target: BasicBlockId(1),
                },
            },
            BasicBlock {
                id: BasicBlockId(3),
                statements: vec![],
                terminator: returned(copy(64)),
            },
        ],
    );
    let liveness = FunctionLiveness::analyze(&function);
    let entry = liveness
        .before_statement(0, 0)
        .unwrap_or_else(|| panic!("missing entry"));
    assert!(entry.contains(63));
    assert!(entry.contains(129));
    assert!(!entry.contains(64));
    let branch = liveness
        .before_terminator(1)
        .unwrap_or_else(|| panic!("missing branch"));
    assert!(branch.contains(63) && branch.contains(64) && branch.contains(129));
    assert!(!branch.contains(65) && !branch.contains(130) && !branch.contains(usize::MAX));
    let exit = liveness
        .before_terminator(3)
        .unwrap_or_else(|| panic!("missing exit"));
    assert!(exit.contains(64));
    assert!(!exit.contains(63) && !exit.contains(129));
    assert_eq!(liveness, FunctionLiveness::analyze(&function));
    assert!(liveness.before_statement(0, 1).is_none());
    assert!(liveness.before_statement(1, usize::MAX).is_none());
    assert!(liveness.before_terminator(4).is_none());
}

#[test]
fn assembly_reads_precede_simultaneous_outputs_and_ignore_out_placeholders() {
    let function = function(
        130,
        vec![BasicBlock {
            id: BasicBlockId(0),
            statements: vec![Statement::Asm {
                source: SOURCE,
                template: String::new(),
                clobbers: vec![],
                noreturn: false,
                contract: RecursionContract::Unknown,
                operands: vec![
                    MirAsmOperand {
                        direction: MirAsmDirection::In,
                        register: "rax".into(),
                        value: copy(0),
                        place: None,
                    },
                    MirAsmOperand {
                        direction: MirAsmDirection::Out,
                        register: "rbx".into(),
                        value: copy(999),
                        place: Some(place(0)),
                    },
                    MirAsmOperand {
                        direction: MirAsmDirection::Out,
                        register: "rcx".into(),
                        value: copy(999),
                        place: Some(Place {
                            local: LocalId(64),
                            projections: vec![Projection::Index(PlaceIndex::Local(LocalId(129)))]
                                .into(),
                        }),
                    },
                    MirAsmOperand {
                        direction: MirAsmDirection::InOut,
                        register: "rdx".into(),
                        value: copy(65),
                        place: Some(place(66)),
                    },
                ],
            }],
            terminator: returned(Operand::Const(Constant::Int(0))),
        }],
    );
    let liveness = FunctionLiveness::analyze(&function);
    let entry = liveness
        .before_statement(0, 0)
        .unwrap_or_else(|| panic!("missing assembly"));
    for local in [0, 64, 65, 129] {
        assert!(entry.contains(local), "local {local}");
    }
    assert!(!entry.contains(66));
    let exit = liveness
        .before_terminator(0)
        .unwrap_or_else(|| panic!("missing exit"));
    for local in 0..130 {
        assert!(!exit.contains(local));
    }
}

#[test]
fn zero_local_functions_retain_statement_and_terminator_boundaries() {
    let function = function(
        0,
        vec![BasicBlock {
            id: BasicBlockId(0),
            statements: vec![Statement::Eval {
                source: SOURCE,
                value: Rvalue::Use {
                    source: SOURCE,
                    ty: Type::I32,
                    operand: Operand::Const(Constant::Int(0)),
                },
            }],
            terminator: returned(Operand::Const(Constant::Int(0))),
        }],
    );
    let liveness = FunctionLiveness::analyze(&function);
    assert!(liveness.before_statement(0, 0).is_some());
    assert!(liveness.before_statement(0, 1).is_none());
    assert!(liveness.before_terminator(0).is_some());
    assert!(liveness.before_terminator(1).is_none());
}

#[test]
fn address_taken_storage_stays_live_after_the_address_is_copied() {
    let function = function(
        2,
        vec![BasicBlock {
            id: BasicBlockId(0),
            statements: vec![
                assign(0, Operand::Const(Constant::Int(7))),
                Statement::Assign {
                    source: SOURCE,
                    target: place(1),
                    value: Rvalue::AddressOf {
                        source: SOURCE,
                        ty: Type::Pointer {
                            pointee: std::sync::Arc::new(Type::I32),
                            mutable: false,
                        },
                        place: place(0),
                    },
                },
                assign(1, Operand::Const(Constant::Int(0))),
            ],
            terminator: returned(Operand::Const(Constant::Int(0))),
        }],
    );
    let live = FunctionLiveness::analyze(&function);
    assert!(
        live.before_terminator(0)
            .is_some_and(|live| live.contains(0))
    );
}
