use ysa_mir::{
    BasicBlock, LocalId, MirFunction, MirModule, Operand, Place, PlaceIndex, Projection, Rvalue,
    Statement, Terminator,
};

pub fn optimize(module: MirModule) -> MirModule {
    MirModule {
        source_path: module.source_path,
        line_starts: module.line_starts,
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
                            && !local_set_contains(&used, target.local)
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
    let mut remap = vec![None; function.locals.len()];

    for index in 0..function.locals.len() {
        let local = LocalId(index as u32);
        if index < function.param_count {
            remap[index] = Some(local);
        } else if local_set_contains(&kept, local) {
            remap[index] = Some(LocalId(next));
            next += 1;
        }
    }

    let locals = function
        .locals
        .into_iter()
        .enumerate()
        .filter_map(|(index, local)| remap[index].is_some().then_some(local))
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

fn used_locals(function: &MirFunction) -> Vec<bool> {
    let mut used = local_set(function.locals.len());
    for block in &function.blocks {
        for statement in &block.statements {
            match statement {
                Statement::Assign { target, value, .. } => {
                    if !target.projections.is_empty() {
                        collect_place_locals(target, &mut used);
                    }
                    collect_rvalue_uses(value, &mut used);
                }
                Statement::Eval { value, .. } => {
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

fn kept_locals(function: &MirFunction) -> Vec<bool> {
    let mut kept = local_set(function.locals.len());
    for index in 0..function.param_count {
        mark_local(&mut kept, LocalId(index as u32));
    }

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

fn collect_rvalue_uses(value: &Rvalue, locals: &mut [bool]) {
    match value {
        Rvalue::Use { operand, .. } => collect_operand_uses(operand, locals),
        Rvalue::Binary { lhs, rhs, .. } => {
            collect_operand_uses(lhs, locals);
            collect_operand_uses(rhs, locals);
        }
        Rvalue::Compare { lhs, rhs, .. } => {
            collect_operand_uses(lhs, locals);
            collect_operand_uses(rhs, locals);
        }
        Rvalue::AggregateStruct { fields, .. } => {
            for field in fields {
                collect_operand_uses(field, locals);
            }
        }
        Rvalue::Variant { payload, .. } => {
            if let Some(payload) = payload {
                collect_operand_uses(payload, locals);
            }
        }
        Rvalue::AddressOf { place, .. } => collect_place_locals(place, locals),
        Rvalue::Cast { value, .. } => collect_operand_uses(value, locals),
        Rvalue::Not { operand, .. } => collect_operand_uses(operand, locals),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {}
        Rvalue::GcAllocator { gc, .. } => collect_operand_uses(gc, locals),
        Rvalue::Alloc {
            allocator_value,
            count,
            ..
        } => {
            collect_operand_uses(allocator_value, locals);
            collect_operand_uses(count, locals)
        }
        Rvalue::Collect { gc, .. } => collect_operand_uses(gc, locals),
        Rvalue::Realloc {
            allocator_value,
            value,
            count,
            ..
        } => {
            collect_operand_uses(allocator_value, locals);
            collect_operand_uses(value, locals);
            collect_operand_uses(count, locals);
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => {
            collect_operand_uses(allocator_value, locals);
            collect_operand_uses(value, locals)
        }
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            collect_operand_uses(dst, locals);
            collect_operand_uses(src, locals);
            if let Some(count) = count {
                collect_operand_uses(count, locals);
            }
        }
        Rvalue::MemSet { dst, value, .. } => {
            collect_operand_uses(dst, locals);
            collect_operand_uses(value, locals);
        }
        Rvalue::SliceIndex { slice, index, .. } => {
            collect_operand_uses(slice, locals);
            collect_operand_uses(index, locals);
        }
        Rvalue::SliceRange {
            slice, start, end, ..
        } => {
            collect_operand_uses(slice, locals);
            collect_operand_uses(start, locals);
            if let Some(end) = end {
                collect_operand_uses(end, locals);
            }
        }
        Rvalue::Call { args, .. } => {
            for arg in args {
                collect_operand_uses(arg, locals);
            }
        }
        Rvalue::CallPtr { callee, args, .. } => {
            collect_operand_uses(callee, locals);
            for arg in args {
                collect_operand_uses(arg, locals);
            }
        }
    }
}

fn collect_operand_uses(operand: &Operand, locals: &mut [bool]) {
    if let Operand::Copy(place) = operand {
        collect_place_locals(place, locals);
    }
}

fn collect_place_locals(place: &Place, locals: &mut [bool]) {
    mark_local(locals, place.local);
    for projection in &place.projections {
        if let Projection::Index(PlaceIndex::Local(local)) = projection {
            mark_local(locals, *local);
        }
    }
}

fn local_set(len: usize) -> Vec<bool> {
    vec![false; len]
}

fn mark_local(locals: &mut [bool], local: LocalId) {
    if let Some(slot) = locals.get_mut(local.0 as usize) {
        *slot = true;
    }
}

fn local_set_contains(locals: &[bool], local: LocalId) -> bool {
    locals.get(local.0 as usize).copied().unwrap_or(false)
}

fn rvalue_is_pure(value: &Rvalue) -> bool {
    !matches!(
        value,
        Rvalue::Call { .. }
            | Rvalue::CallPtr { .. }
            | Rvalue::Alloc { .. }
            | Rvalue::Collect { .. }
            | Rvalue::Realloc { .. }
            | Rvalue::Free { .. }
    )
}

fn remap_block(block: BasicBlock, remap: &[Option<LocalId>]) -> BasicBlock {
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

fn remap_statement(statement: Statement, remap: &[Option<LocalId>]) -> Statement {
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

fn remap_terminator(terminator: Terminator, remap: &[Option<LocalId>]) -> Terminator {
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

fn remap_rvalue(value: Rvalue, remap: &[Option<LocalId>]) -> Rvalue {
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
        Rvalue::Compare {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => Rvalue::Compare {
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
        Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload,
        } => Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload: payload.map(|payload| remap_operand(payload, remap)),
        },
        Rvalue::AddressOf { source, ty, place } => Rvalue::AddressOf {
            source,
            ty,
            place: remap_place(place, remap),
        },
        Rvalue::Cast {
            source,
            kind,
            ty,
            source_ty,
            value,
        } => Rvalue::Cast {
            source,
            kind,
            ty,
            source_ty,
            value: remap_operand(value, remap),
        },
        Rvalue::Not { source, operand } => Rvalue::Not {
            source,
            operand: remap_operand(operand, remap),
        },
        Rvalue::GcEnable { source } => Rvalue::GcEnable { source },
        Rvalue::InitGc { source } => Rvalue::InitGc { source },
        Rvalue::GcAllocator { source, gc } => Rvalue::GcAllocator {
            source,
            gc: remap_operand(gc, remap),
        },
        Rvalue::Alloc {
            source,
            allocator_value,
            ty,
            element_ty,
            count,
        } => Rvalue::Alloc {
            source,
            allocator_value: remap_operand(allocator_value, remap),
            ty,
            element_ty,
            count: remap_operand(count, remap),
        },
        Rvalue::Collect { source, gc } => Rvalue::Collect {
            source,
            gc: remap_operand(gc, remap),
        },
        Rvalue::Realloc {
            source,
            allocator_value,
            ty,
            value,
            count,
        } => Rvalue::Realloc {
            source,
            allocator_value: remap_operand(allocator_value, remap),
            ty,
            value: remap_operand(value, remap),
            count: remap_operand(count, remap),
        },
        Rvalue::Free {
            source,
            allocator_value,
            value,
        } => Rvalue::Free {
            source,
            allocator_value: remap_operand(allocator_value, remap),
            value: remap_operand(value, remap),
        },
        Rvalue::MemCopy {
            source,
            dst,
            src,
            count,
        } => Rvalue::MemCopy {
            source,
            dst: remap_operand(dst, remap),
            src: remap_operand(src, remap),
            count: count.map(|count| remap_operand(count, remap)),
        },
        Rvalue::MemSet { source, dst, value } => Rvalue::MemSet {
            source,
            dst: remap_operand(dst, remap),
            value: remap_operand(value, remap),
        },
        Rvalue::SliceIndex {
            source,
            element_ty,
            slice,
            index,
        } => Rvalue::SliceIndex {
            source,
            element_ty,
            slice: remap_operand(slice, remap),
            index: remap_operand(index, remap),
        },
        Rvalue::SliceRange {
            source,
            ty,
            slice,
            start,
            end,
        } => Rvalue::SliceRange {
            source,
            ty,
            slice: remap_operand(slice, remap),
            start: remap_operand(start, remap),
            end: end.map(|end| remap_operand(end, remap)),
        },
        Rvalue::Call {
            source,
            ty,
            callee,
            abi,
            safepoint,
            args,
        } => Rvalue::Call {
            source,
            ty,
            callee,
            abi,
            safepoint,
            args: args
                .into_iter()
                .map(|arg| remap_operand(arg, remap))
                .collect(),
        },
        Rvalue::CallPtr {
            source,
            ty,
            callee,
            params,
            return_type,
            args,
        } => Rvalue::CallPtr {
            source,
            ty,
            callee: remap_operand(callee, remap),
            params,
            return_type,
            args: args
                .into_iter()
                .map(|arg| remap_operand(arg, remap))
                .collect(),
        },
    }
}

fn remap_operand(operand: Operand, remap: &[Option<LocalId>]) -> Operand {
    match operand {
        Operand::Const(_) => operand,
        Operand::Copy(place) => Operand::Copy(remap_place(place, remap)),
    }
}

fn remap_place(place: Place, remap: &[Option<LocalId>]) -> Place {
    Place {
        local: remap_local(place.local, remap),
        projections: place
            .projections
            .into_iter()
            .map(|projection| match projection {
                Projection::Deref => Projection::Deref,
                Projection::Field(index) => Projection::Field(index),
                Projection::Index(PlaceIndex::Const(index)) => {
                    Projection::Index(PlaceIndex::Const(index))
                }
                Projection::Index(PlaceIndex::Local(local)) => {
                    Projection::Index(PlaceIndex::Local(remap_local(local, remap)))
                }
            })
            .collect(),
    }
}

fn remap_local(local: LocalId, remap: &[Option<LocalId>]) -> LocalId {
    remap
        .get(local.0 as usize)
        .and_then(|local| *local)
        .unwrap_or_else(|| panic!("missing local remap for `{}`", local.0))
}
