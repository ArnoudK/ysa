use crate::{
    MirAsmDirection, MirFunction, Operand, Place, PlaceIndex, Projection, Rvalue, Statement,
    Terminator,
};

/// Dense live-local sets at each executable point in one MIR function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionLiveness {
    statement_entries: Vec<Vec<Vec<bool>>>,
    terminator_entries: Vec<Vec<bool>>,
}

impl FunctionLiveness {
    /// Computes backward local liveness to a fixed point over the function CFG.
    #[must_use]
    pub fn analyze(function: &MirFunction) -> Self {
        let local_count = function.locals.len();
        let mut block_entries = vec![vec![false; local_count]; function.blocks.len()];

        loop {
            let mut changed = false;
            for block in function.blocks.iter().rev() {
                let mut live =
                    terminator_successor_liveness(&block.terminator, &block_entries, local_count);
                mark_terminator_uses(&block.terminator, &mut live);
                for statement in block.statements.iter().rev() {
                    transfer_statement(statement, &mut live);
                }
                let entry = &mut block_entries[block.id.0 as usize];
                if *entry != live {
                    *entry = live;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut statement_entries = Vec::with_capacity(function.blocks.len());
        let mut terminator_entries = Vec::with_capacity(function.blocks.len());
        for block in &function.blocks {
            let mut live =
                terminator_successor_liveness(&block.terminator, &block_entries, local_count);
            mark_terminator_uses(&block.terminator, &mut live);
            terminator_entries.push(live.clone());
            let mut entries = vec![vec![false; local_count]; block.statements.len()];
            for (index, statement) in block.statements.iter().enumerate().rev() {
                transfer_statement(statement, &mut live);
                entries[index].clone_from(&live);
            }
            statement_entries.push(entries);
        }

        Self {
            statement_entries,
            terminator_entries,
        }
    }

    /// Returns locals live before a statement.
    #[must_use]
    pub fn before_statement(&self, block: usize, statement: usize) -> Option<&[bool]> {
        self.statement_entries
            .get(block)?
            .get(statement)
            .map(Vec::as_slice)
    }

    /// Returns locals live before a block terminator.
    #[must_use]
    pub fn before_terminator(&self, block: usize) -> Option<&[bool]> {
        self.terminator_entries.get(block).map(Vec::as_slice)
    }
}

fn terminator_successor_liveness(
    terminator: &Terminator,
    block_entries: &[Vec<bool>],
    local_count: usize,
) -> Vec<bool> {
    let mut live = vec![false; local_count];
    match terminator {
        Terminator::Unreachable { .. } | Terminator::Return { .. } => {}
        Terminator::Goto { target } => union(&mut live, &block_entries[target.0 as usize]),
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                union(&mut live, &block_entries[target.0 as usize]);
            }
            if let Some(target) = otherwise {
                union(&mut live, &block_entries[target.0 as usize]);
            }
        }
    }
    live
}

fn transfer_statement(statement: &Statement, live: &mut [bool]) {
    match statement {
        Statement::Assign { target, value, .. } => {
            if target.projections.is_empty() {
                set_live(live, target.local, false);
            } else {
                mark_place(target, live);
            }
            mark_rvalue_uses(value, live);
        }
        Statement::Eval { value, .. } => mark_rvalue_uses(value, live),
        Statement::Asm { operands, .. } => {
            for operand in operands {
                if let Some(place) = &operand.place {
                    if place.projections.is_empty() {
                        set_live(live, place.local, false);
                    } else {
                        mark_place(place, live);
                    }
                }
                if !matches!(operand.direction, MirAsmDirection::Out) {
                    mark_operand(&operand.value, live);
                }
            }
        }
    }
}

fn mark_terminator_uses(terminator: &Terminator, live: &mut [bool]) {
    match terminator {
        Terminator::Return { value, .. } => {
            if let Some(value) = value {
                mark_operand(value, live);
            }
        }
        Terminator::Unreachable { .. } | Terminator::Goto { .. } => {}
        Terminator::Switch { discr, .. } => mark_operand(discr, live),
    }
}

fn mark_volatile_store_uses(value: &Rvalue, live: &mut [bool]) {
    let Rvalue::VolatileStore { pointer, value, .. } = value else {
        return;
    };
    mark_operand(pointer, live);
    mark_operand(value, live);
}

fn mark_memory_rvalue_uses(value: &Rvalue, live: &mut [bool]) {
    match value {
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            mark_operand(dst, live);
            mark_operand(src, live);
            if let Some(count) = count {
                mark_operand(count, live);
            }
        }
        Rvalue::MemSet { dst, value, .. } => {
            mark_operand(dst, live);
            mark_operand(value, live);
        }
        _ => {}
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "rvalue dispatch is exhaustive in one place"
)]
fn mark_rvalue_uses(value: &Rvalue, live: &mut [bool]) {
    match value {
        Rvalue::Assert {
            condition, info, ..
        } => {
            mark_operand(condition, live);
            for capture in &info.captures {
                mark_operand(&capture.snapshot, live);
            }
        }
        Rvalue::Use { operand, .. }
        | Rvalue::AtomicInit { value: operand, .. }
        | Rvalue::AtomicLoad {
            pointer: operand, ..
        }
        | Rvalue::VolatileLoad {
            pointer: operand, ..
        }
        | Rvalue::Cast { value: operand, .. }
        | Rvalue::Not { operand, .. }
        | Rvalue::GcAllocator { gc: operand, .. }
        | Rvalue::Collect { gc: operand, .. }
        | Rvalue::Closure {
            environment: operand,
            ..
        }
        | Rvalue::ProtocolObject {
            object: operand, ..
        } => mark_operand(operand, live),
        Rvalue::Binary { lhs, rhs, .. } | Rvalue::Compare { lhs, rhs, .. } => {
            mark_operand(lhs, live);
            mark_operand(rhs, live);
        }
        Rvalue::GcSpawn { gc, arg, out, .. } => {
            mark_operand(gc, live);
            mark_operand(arg, live);
            mark_operand(out, live);
        }
        Rvalue::GcJoin { gc, handle, .. } => {
            mark_operand(gc, live);
            mark_operand(handle, live);
        }
        Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => mark_atomic_rvalue_uses(value, live),
        Rvalue::VolatileStore { .. } => mark_volatile_store_uses(value, live),
        Rvalue::AggregateStruct { fields, .. } => {
            for field in fields {
                mark_operand(field, live);
            }
        }
        Rvalue::Variant { payload, .. } => {
            if let Some(payload) = payload {
                mark_operand(payload, live);
            }
        }
        Rvalue::AddressOf { place, .. } => mark_place(place, live),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {}
        Rvalue::Alloc {
            allocator_value,
            count,
            ..
        } => {
            mark_operand(allocator_value, live);
            mark_operand(count, live);
        }
        Rvalue::Realloc {
            allocator_value,
            value,
            count,
            ..
        } => {
            mark_operand(allocator_value, live);
            mark_operand(value, live);
            mark_operand(count, live);
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => {
            mark_operand(allocator_value, live);
            mark_operand(value, live);
        }
        Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => mark_memory_rvalue_uses(value, live),
        Rvalue::SliceIndex { slice, index, .. } => {
            mark_operand(slice, live);
            mark_operand(index, live);
        }
        Rvalue::SliceRange {
            slice, start, end, ..
        } => {
            mark_operand(slice, live);
            mark_operand(start, live);
            if let Some(end) = end {
                mark_operand(end, live);
            }
        }
        Rvalue::Call { args, .. } => mark_call_operands(None, args, live),
        Rvalue::CallPtr { callee, args, .. } => mark_call_operands(Some(callee), args, live),
        Rvalue::ProtocolCall { object, args, .. } => {
            mark_call_operands(Some(object), args, live);
        }
    }
}

fn mark_call_operands(receiver: Option<&Operand>, args: &[Operand], live: &mut [bool]) {
    if let Some(receiver) = receiver {
        mark_operand(receiver, live);
    }
    for argument in args {
        mark_operand(argument, live);
    }
}

fn mark_atomic_rvalue_uses(value: &Rvalue, live: &mut [bool]) {
    match value {
        Rvalue::AtomicStore { pointer, value, .. } | Rvalue::AtomicRmw { pointer, value, .. } => {
            mark_operand(pointer, live);
            mark_operand(value, live);
        }
        Rvalue::AtomicCompareExchange {
            pointer,
            expected,
            desired,
            ..
        } => {
            mark_operand(pointer, live);
            mark_operand(expected, live);
            mark_operand(desired, live);
        }
        _ => {}
    }
}

fn mark_operand(operand: &Operand, live: &mut [bool]) {
    if let Operand::Copy(place) = operand {
        mark_place(place, live);
    }
}

fn mark_place(place: &Place, live: &mut [bool]) {
    set_live(live, place.local, true);
    for projection in &place.projections {
        if let Projection::Index(PlaceIndex::Local(local)) = projection {
            set_live(live, *local, true);
        }
    }
}

fn set_live(live: &mut [bool], local: crate::LocalId, value: bool) {
    if let Some(slot) = live.get_mut(local.0 as usize) {
        *slot = value;
    }
}

fn union(target: &mut [bool], source: &[bool]) {
    for (target, source) in target.iter_mut().zip(source) {
        *target |= *source;
    }
}

#[cfg(test)]
mod tests {
    use ysa_sema::analyze;
    use ysa_syntax::parse;

    use super::*;
    use crate::lower_to_mir;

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

    #[test]
    fn dead_overwritten_gc_locals_are_not_live_at_collection() {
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
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let module = lower_to_mir(&analysis.module).required();
        let function = &module.functions[0];
        let liveness = FunctionLiveness::analyze(function);
        let first = function
            .locals
            .iter()
            .position(|local| local.name == "first")
            .unwrap_or_else(|| panic!("test MIR must contain `first`"));
        let second = function
            .locals
            .iter()
            .position(|local| local.name == "second")
            .unwrap_or_else(|| panic!("test MIR must contain `second`"));
        let (block, statement) = function
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block_index, block)| {
                block
                    .statements
                    .iter()
                    .position(|statement| {
                        matches!(
                            statement,
                            Statement::Assign {
                                value: Rvalue::Collect { .. },
                                ..
                            }
                        )
                    })
                    .map(|statement| (block_index, statement))
            })
            .unwrap_or_else(|| panic!("test MIR must contain a collection statement"));
        let live = liveness
            .before_statement(block, statement)
            .unwrap_or_else(|| panic!("collection statement must have liveness"));

        assert!(!live[first]);
        assert!(!live[second]);
    }
}
