use std::ops::Range;

use crate::{LocalId, MirFunction, Statement, Terminator};

/// A borrowed packed set of locals live at one executable point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveLocals<'a>(&'a [u64]);

impl LiveLocals<'_> {
    /// Reports whether a local index is live. Out-of-range indices are absent.
    #[must_use]
    pub fn contains(self, local: usize) -> bool {
        self.0
            .get(local / 64)
            .is_some_and(|word| word & (1 << (local % 64)) != 0)
    }
}

/// Packed live-local sets at each executable point in one MIR function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionLiveness {
    block_statements: Vec<Range<usize>>,
    entries: Vec<u64>,
    words_per_entry: usize,
}

impl FunctionLiveness {
    /// Computes backward local liveness to a fixed point over validated MIR.
    #[must_use]
    pub fn analyze(function: &MirFunction) -> Self {
        let words = function.locals.len().div_ceil(64);
        let mut address_taken = vec![0; words];
        for block in &function.blocks {
            for statement in &block.statements {
                if let Statement::Assign { value, .. } | Statement::Eval { value, .. } = statement
                    && let crate::Rvalue::AddressOf { place, .. } = value
                {
                    set_live(&mut address_taken, place.local, true);
                }
            }
        }
        let mut block_entries = vec![0; function.blocks.len() * words];
        let mut live = vec![0; words];
        loop {
            let mut changed = false;
            for block in function.blocks.iter().rev() {
                successor_liveness(&block.terminator, &block_entries, &mut live);
                block
                    .terminator
                    .visit_locals(|local| set_live(&mut live, local, true));
                for statement in block.statements.iter().rev() {
                    transfer_statement(statement, &mut live);
                    union_locals(&mut live, &address_taken);
                }
                let start = block.id.0 as usize * words;
                let entry = &mut block_entries[start..start + words];
                if *entry != live {
                    entry.copy_from_slice(&live);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        let mut point_count = 0;
        let block_statements: Vec<_> = function
            .blocks
            .iter()
            .map(|block| {
                let start = point_count;
                point_count += block.statements.len() + 1;
                start..point_count - 1
            })
            .collect();
        // One allocation holds all statement and terminator snapshots. Each
        // local costs one bit rather than one byte at every executable point.
        let mut entries = vec![0; point_count * words];
        for (block, range) in function.blocks.iter().zip(&block_statements) {
            successor_liveness(&block.terminator, &block_entries, &mut live);
            block
                .terminator
                .visit_locals(|local| set_live(&mut live, local, true));
            union_locals(&mut live, &address_taken);
            entries[range.end * words..(range.end + 1) * words].copy_from_slice(&live);
            for (index, statement) in block.statements.iter().enumerate().rev() {
                transfer_statement(statement, &mut live);
                union_locals(&mut live, &address_taken);
                let start = (range.start + index) * words;
                entries[start..start + words].copy_from_slice(&live);
            }
        }
        Self {
            block_statements,
            entries,
            words_per_entry: words,
        }
    }

    /// Returns locals live before a statement, or `None` for an invalid point.
    #[must_use]
    pub fn before_statement(&self, block: usize, statement: usize) -> Option<LiveLocals<'_>> {
        let range = self.block_statements.get(block)?;
        (statement < range.len()).then(|| self.entry(range.start + statement))
    }

    /// Returns locals live before a block terminator, or `None` for an invalid block.
    #[must_use]
    pub fn before_terminator(&self, block: usize) -> Option<LiveLocals<'_>> {
        Some(self.entry(self.block_statements.get(block)?.end))
    }

    fn entry(&self, point: usize) -> LiveLocals<'_> {
        let start = point * self.words_per_entry;
        LiveLocals(&self.entries[start..start + self.words_per_entry])
    }
}

fn union_locals(live: &mut [u64], other: &[u64]) {
    for (live, other) in live.iter_mut().zip(other) {
        *live |= other;
    }
}

fn successor_liveness(terminator: &Terminator, entries: &[u64], live: &mut [u64]) {
    live.fill(0);
    let mut union = |target: crate::BasicBlockId| {
        let words = live.len();
        let start = target.0 as usize * words;
        for (target, source) in live.iter_mut().zip(&entries[start..start + words]) {
            *target |= *source;
        }
    };
    match terminator {
        Terminator::Unreachable { .. } | Terminator::Return { .. } => {}
        Terminator::Goto { target } => union(*target),
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for (_, target) in arms {
                union(*target);
            }
            if let Some(target) = otherwise {
                union(*target);
            }
        }
    }
}

fn transfer_statement(statement: &Statement, live: &mut [u64]) {
    match statement {
        Statement::Assign { target, .. } if target.projections.is_empty() => {
            set_live(live, target.local, false);
        }
        Statement::Asm { operands, .. } => {
            // All outputs are simultaneous: kill them before adding input uses.
            for operand in operands {
                if operand.direction != crate::MirAsmDirection::In
                    && let Some(place) = &operand.place
                    && place.projections.is_empty()
                {
                    set_live(live, place.local, false);
                }
            }
        }
        Statement::Assign { .. } | Statement::Eval { .. } => {}
    }
    statement.visit_local_uses(|local| set_live(live, local, true));
}

fn set_live(live: &mut [u64], local: LocalId, value: bool) {
    let index = local.0 as usize;
    let mask = 1 << (index % 64);
    if value {
        live[index / 64] |= mask;
    } else {
        live[index / 64] &= !mask;
    }
}

#[cfg(test)]
mod tests;
