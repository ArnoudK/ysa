//! Definite local initialization across reachable control-flow paths.

use super::{
    MirFunction, MirModule, MirValidationError, block_error, statement_source, terminator_source,
};
use crate::{BasicBlockId, MirAsmDirection, Statement, Terminator};

fn successors(terminator: &Terminator, mut visit: impl FnMut(BasicBlockId)) {
    match terminator {
        Terminator::Goto { target } => visit(*target),
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                visit(*target);
            }
            if let Some(target) = otherwise {
                visit(*target);
            }
        }
        Terminator::Return { .. } | Terminator::Unreachable { .. } => {}
    }
}

fn define(statement: &Statement, initialized: &mut [bool]) {
    match statement {
        Statement::Assign { target, .. } if target.projections.is_empty() => {
            initialized[target.local.0 as usize] = true;
        }
        Statement::Asm { operands, .. } => {
            for operand in operands {
                if operand.direction != MirAsmDirection::In
                    && let Some(place) = &operand.place
                    && place.projections.is_empty()
                {
                    initialized[place.local.0 as usize] = true;
                }
            }
        }
        Statement::Assign { .. } | Statement::Eval { .. } => {}
    }
}

pub(super) fn validate_initialization(
    module: &MirModule,
    function: &MirFunction,
) -> Result<(), MirValidationError> {
    let mut predecessors = vec![Vec::new(); function.blocks.len()];
    let mut reachable = vec![false; function.blocks.len()];
    let mut pending = vec![BasicBlockId(0)];
    while let Some(id) = pending.pop() {
        let index = id.0 as usize;
        if std::mem::replace(&mut reachable[index], true) {
            continue;
        }
        successors(&function.blocks[index].terminator, |target| {
            predecessors[target.0 as usize].push(index);
            pending.push(target);
        });
    }
    let mut entry = vec![vec![true; function.locals.len()]; function.blocks.len()];
    let mut exit = entry.clone();
    let parameters: Vec<_> = (0..function.locals.len())
        .map(|index| index < function.param_count)
        .collect();
    loop {
        let mut changed = false;
        for (index, block) in function.blocks.iter().enumerate() {
            if !reachable[index] {
                continue;
            }
            let mut initialized = if index == 0 {
                parameters.clone()
            } else {
                vec![true; function.locals.len()]
            };
            for predecessor in &predecessors[index] {
                for (initialized, incoming) in initialized.iter_mut().zip(&exit[*predecessor]) {
                    *initialized &= *incoming;
                }
            }
            entry[index].clone_from(&initialized);
            for statement in &block.statements {
                define(statement, &mut initialized);
            }
            if exit[index] != initialized {
                exit[index] = initialized;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for (index, block) in function.blocks.iter().enumerate() {
        if !reachable[index] {
            continue;
        }
        let initialized = &mut entry[index];
        for statement in &block.statements {
            let mut missing = None;
            statement.visit_local_uses(|local| {
                if !initialized[local.0 as usize] {
                    missing = Some(local);
                }
            });
            if let Some(local) = missing {
                return Err(block_error(
                    module,
                    function,
                    block.id,
                    Some(statement_source(statement).span),
                    format!(
                        "local `{}` may be read before initialization",
                        function.locals[local.0 as usize].name
                    ),
                ));
            }
            define(statement, initialized);
        }
        let mut missing = None;
        block.terminator.visit_locals(|local| {
            if !initialized[local.0 as usize] {
                missing = Some(local);
            }
        });
        if let Some(local) = missing {
            return Err(block_error(
                module,
                function,
                block.id,
                terminator_source(&block.terminator).map(|source| source.span),
                format!(
                    "local `{}` may be read before initialization",
                    function.locals[local.0 as usize].name
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BasicBlock, Constant, Local, LocalId, MirFunction, MirStructTable, Operand, Place,
        PlaceProjections, Rvalue, SourceInfo, validate_mir,
    };
    use ysa_diagnostics::Span;
    use ysa_sema::{CanonicalPath, ModuleKey, Type};

    #[test]
    fn initialization_requires_a_definition_on_every_incoming_branch() {
        let source = SourceInfo {
            span: Span::new(7, 12),
        };
        let place = Place {
            local: LocalId(0),
            projections: PlaceProjections::new(),
        };
        let assignment = Statement::Assign {
            source,
            target: place.clone(),
            value: Rvalue::Use {
                source,
                ty: Type::I32,
                operand: Operand::Const(Constant::Int(1)),
            },
        };
        let mut module = MirModule {
            source_path: Some("root.ysa".into()),
            structs: MirStructTable::new(),
            global_asm: vec![],
            functions: vec![MirFunction {
                name: "main".into(),
                canonical_path: CanonicalPath::new(ModuleKey::SourcePath("imported.ysa".into()))
                    .child("main"),
                source: None,
                export: None,
                gc_enabled: false,
                param_count: 0,
                return_type: Type::I32,
                locals: vec![Local {
                    name: "value".into(),
                    definition_span: Some(source.span),
                    ty: Type::I32,
                    mutable: true,
                }],
                blocks: vec![
                    BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![],
                        terminator: Terminator::Switch {
                            source,
                            discr: Operand::Const(Constant::Bool(true)),
                            arms: vec![(Constant::Bool(true), BasicBlockId(1))],
                            otherwise: Some(BasicBlockId(2)),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(1),
                        statements: vec![assignment.clone()],
                        terminator: Terminator::Goto {
                            target: BasicBlockId(3),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(2),
                        statements: vec![],
                        terminator: Terminator::Goto {
                            target: BasicBlockId(3),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(3),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: Some(source),
                            value: Some(Operand::Copy(place)),
                        },
                    },
                ],
            }],
        };
        let Err(error) = validate_mir(&module) else {
            panic!("partially initialized value accepted");
        };
        assert!(error.message.contains("before initialization"));
        assert_eq!(error.span, Some(source.span));
        assert_eq!(error.source_path.as_deref(), Some("imported.ysa"));
        module.functions[0].blocks[2].statements.push(assignment);
        assert!(validate_mir(&module).is_ok());
    }
}
