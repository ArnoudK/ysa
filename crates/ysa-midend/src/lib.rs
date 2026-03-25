use std::collections::{HashMap, HashSet};

use ysa_mir::{
    BasicBlock, LocalId, MirFunction, MirModule, Operand, Place, Projection, Rvalue, Statement,
    Terminator,
};

pub fn optimize(module: MirModule) -> MirModule {
    MirModule {
        source_path: module.source_path,
        structs: module.structs,
        functions: module
            .functions
            .into_iter()
            .map(optimize_function)
            .collect(),
    }
}

fn optimize_function(mut function: MirFunction) -> MirFunction {
    remove_dead_pure_assignments(&mut function);
    compact_locals(function)
}

fn remove_dead_pure_assignments(function: &mut MirFunction) {
    loop {
        let used = used_locals(function);
        let mut changed = false;

        for block in &mut function.blocks {
            let before = block.statements.len();
            block.statements.retain(|statement| {
                !matches!(
                    statement,
                    Statement::Assign { target, value, .. }
                        if target.projections.is_empty()
                            && target.local.0 as usize >= function.param_count
                            && !used.contains(&target.local)
                            && rvalue_is_pure(value)
                )
            });
            changed |= block.statements.len() != before;
        }

        if !changed {
            break;
        }
    }
}

fn compact_locals(function: MirFunction) -> MirFunction {
    let kept = kept_locals(&function);
    let mut next = function.param_count as u32;
    let mut remap = HashMap::new();

    for index in 0..function.locals.len() {
        let local = LocalId(index as u32);
        if index < function.param_count {
            remap.insert(local, local);
        } else if kept.contains(&local) {
            remap.insert(local, LocalId(next));
            next += 1;
        }
    }

    let locals = function
        .locals
        .into_iter()
        .enumerate()
        .filter_map(|(index, local)| remap.contains_key(&LocalId(index as u32)).then_some(local))
        .collect();

    MirFunction {
        locals,
        blocks: function
            .blocks
            .into_iter()
            .map(|block| remap_block(block, &remap))
            .collect(),
        ..function
    }
}

fn used_locals(function: &MirFunction) -> HashSet<LocalId> {
    let mut used = HashSet::new();
    for block in &function.blocks {
        for statement in &block.statements {
            match statement {
                Statement::Assign { value, .. } | Statement::Eval { value, .. } => {
                    collect_rvalue_uses(value, &mut used);
                }
            }
        }
        match &block.terminator {
            Terminator::Return {
                value: Some(value), ..
            } => collect_operand_uses(value, &mut used),
            Terminator::Return { value: None, .. } | Terminator::Goto { .. } => {}
            Terminator::Switch { discr, .. } => collect_operand_uses(discr, &mut used),
        }
    }
    used
}

fn kept_locals(function: &MirFunction) -> HashSet<LocalId> {
    let mut kept = (0..function.param_count)
        .map(|index| LocalId(index as u32))
        .collect::<HashSet<_>>();

    for block in &function.blocks {
        for statement in &block.statements {
            match statement {
                Statement::Assign { target, value, .. } => {
                    collect_place_locals(target, &mut kept);
                    collect_rvalue_uses(value, &mut kept);
                }
                Statement::Eval { value, .. } => collect_rvalue_uses(value, &mut kept),
            }
        }
        match &block.terminator {
            Terminator::Return {
                value: Some(value), ..
            } => collect_operand_uses(value, &mut kept),
            Terminator::Return { value: None, .. } | Terminator::Goto { .. } => {}
            Terminator::Switch { discr, .. } => collect_operand_uses(discr, &mut kept),
        }
    }

    kept
}

fn collect_rvalue_uses(value: &Rvalue, locals: &mut HashSet<LocalId>) {
    match value {
        Rvalue::Use { operand, .. } => collect_operand_uses(operand, locals),
        Rvalue::Binary { lhs, rhs, .. } => {
            collect_operand_uses(lhs, locals);
            collect_operand_uses(rhs, locals);
        }
        Rvalue::AggregateStruct { fields, .. } => {
            for field in fields {
                collect_operand_uses(field, locals);
            }
        }
        Rvalue::Call { args, .. } => {
            for arg in args {
                collect_operand_uses(arg, locals);
            }
        }
    }
}

fn collect_operand_uses(operand: &Operand, locals: &mut HashSet<LocalId>) {
    if let Operand::Copy(place) = operand {
        collect_place_locals(place, locals);
    }
}

fn collect_place_locals(place: &Place, locals: &mut HashSet<LocalId>) {
    locals.insert(place.local);
}

fn rvalue_is_pure(value: &Rvalue) -> bool {
    !matches!(value, Rvalue::Call { .. })
}

fn remap_block(block: BasicBlock, remap: &HashMap<LocalId, LocalId>) -> BasicBlock {
    BasicBlock {
        id: block.id,
        statements: block
            .statements
            .into_iter()
            .map(|statement| remap_statement(statement, remap))
            .collect(),
        terminator: remap_terminator(block.terminator, remap),
    }
}

fn remap_statement(statement: Statement, remap: &HashMap<LocalId, LocalId>) -> Statement {
    match statement {
        Statement::Assign {
            source,
            target,
            value,
        } => Statement::Assign {
            source,
            target: remap_place(target, remap),
            value: remap_rvalue(value, remap),
        },
        Statement::Eval { source, value } => Statement::Eval {
            source,
            value: remap_rvalue(value, remap),
        },
    }
}

fn remap_terminator(terminator: Terminator, remap: &HashMap<LocalId, LocalId>) -> Terminator {
    match terminator {
        Terminator::Return { source, value } => Terminator::Return {
            source,
            value: value.map(|value| remap_operand(value, remap)),
        },
        Terminator::Goto { target } => Terminator::Goto { target },
        Terminator::Switch {
            source,
            discr,
            arms,
            otherwise,
        } => Terminator::Switch {
            source,
            discr: remap_operand(discr, remap),
            arms,
            otherwise,
        },
    }
}

fn remap_rvalue(value: Rvalue, remap: &HashMap<LocalId, LocalId>) -> Rvalue {
    match value {
        Rvalue::Use {
            source,
            ty,
            operand,
        } => Rvalue::Use {
            source,
            ty,
            operand: remap_operand(operand, remap),
        },
        Rvalue::Binary {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => Rvalue::Binary {
            source,
            ty,
            lhs: remap_operand(lhs, remap),
            op,
            rhs: remap_operand(rhs, remap),
        },
        Rvalue::AggregateStruct { source, ty, fields } => Rvalue::AggregateStruct {
            source,
            ty,
            fields: fields
                .into_iter()
                .map(|field| remap_operand(field, remap))
                .collect(),
        },
        Rvalue::Call {
            source,
            ty,
            callee,
            args,
        } => Rvalue::Call {
            source,
            ty,
            callee,
            args: args
                .into_iter()
                .map(|arg| remap_operand(arg, remap))
                .collect(),
        },
    }
}

fn remap_operand(operand: Operand, remap: &HashMap<LocalId, LocalId>) -> Operand {
    match operand {
        Operand::Const(_) => operand,
        Operand::Copy(place) => Operand::Copy(remap_place(place, remap)),
    }
}

fn remap_place(place: Place, remap: &HashMap<LocalId, LocalId>) -> Place {
    Place {
        local: *remap
            .get(&place.local)
            .unwrap_or_else(|| panic!("missing local remap for `{}`", place.local.0)),
        projections: place
            .projections
            .into_iter()
            .map(|projection| match projection {
                Projection::Field(index) => Projection::Field(index),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use ysa_diagnostics::Span;
    use ysa_mir::{BasicBlockId, Constant, Local, SourceInfo};
    use ysa_sema::Type;

    use super::*;

    #[test]
    fn removes_dead_pure_assignments_and_compacts_locals() {
        let module = MirModule {
            source_path: Some("demo.ysa".to_string()),
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "demo.ysa::main".to_string(),
                param_count: 0,
                locals: vec![
                    Local {
                        name: "value".to_string(),
                        ty: Type::I32,
                        mutable: false,
                    },
                    Local {
                        name: "unused".to_string(),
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
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: Span::new(0, 0),
                                },
                                ty: Type::I32,
                                operand: Operand::Const(Constant::Int(1)),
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
                                operand: Operand::Const(Constant::Int(2)),
                            },
                        },
                    ],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Copy(Place {
                            local: LocalId(0),
                            projections: Vec::new(),
                        })),
                    },
                }],
                return_type: Type::I32,
            }],
        };

        let optimized = optimize(module);
        let function = &optimized.functions[0];

        assert_eq!(function.locals.len(), 1);
        assert_eq!(function.blocks[0].statements.len(), 1);
        assert_eq!(function.locals[0].name, "value");
    }

    #[test]
    fn keeps_calls_assigned_to_dead_locals() {
        let module = MirModule {
            source_path: Some("demo.ysa".to_string()),
            structs: HashMap::new(),
            functions: vec![
                MirFunction {
                    name: "callee".to_string(),
                    canonical_name: "demo.ysa::callee".to_string(),
                    param_count: 0,
                    locals: vec![],
                    blocks: vec![BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(1))),
                        },
                    }],
                    return_type: Type::I32,
                },
                MirFunction {
                    name: "main".to_string(),
                    canonical_name: "demo.ysa::main".to_string(),
                    param_count: 0,
                    locals: vec![Local {
                        name: "unused".to_string(),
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
                                projections: Vec::new(),
                            },
                            value: Rvalue::Call {
                                source: SourceInfo {
                                    span: Span::new(0, 0),
                                },
                                ty: Type::I32,
                                callee: "demo.ysa::callee".to_string(),
                                args: Vec::new(),
                            },
                        }],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(0))),
                        },
                    }],
                    return_type: Type::I32,
                },
            ],
        };

        let optimized = optimize(module);
        let function = &optimized.functions[1];

        assert_eq!(function.locals.len(), 1);
        assert_eq!(function.blocks[0].statements.len(), 1);
    }
}
