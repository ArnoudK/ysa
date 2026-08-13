//! Allocation metadata, address lookup, and raw block reclamation.

use crate::TraceFn;
use std::alloc::{Layout, dealloc};
use std::collections::HashMap;

#[derive(Clone)]
pub(crate) struct AllocationRecord {
    pub(crate) base: usize,
    pub(crate) size: usize,
    pub(crate) align: usize,
    pub(crate) trace: Option<TraceFn>,
    pub(crate) element_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AllocationAddressRange {
    base: usize,
    end: usize,
    allocation_id: usize,
}

pub(crate) struct AllocationAddressIndex {
    ranges: Box<[AllocationAddressRange]>,
}

impl AllocationAddressIndex {
    pub(crate) fn new(allocations: &HashMap<usize, AllocationRecord>) -> Self {
        let mut ranges = allocations
            .iter()
            .map(|(allocation_id, allocation)| AllocationAddressRange {
                base: allocation.base,
                end: allocation.base.saturating_add(allocation.size.max(1)),
                allocation_id: *allocation_id,
            })
            .collect::<Vec<_>>();
        ranges.sort_unstable_by_key(|range| range.base);
        for adjacent in ranges.windows(2) {
            assert!(
                adjacent[0].end <= adjacent[1].base,
                "GC allocation address ranges overlap"
            );
        }
        Self {
            ranges: ranges.into_boxed_slice(),
        }
    }

    pub(crate) fn allocation_containing(&self, address: usize) -> Option<usize> {
        let insertion = self.ranges.partition_point(|range| range.base <= address);
        let candidate = insertion
            .checked_sub(1)
            .and_then(|index| self.ranges.get(index))?;
        (address < candidate.end).then_some(candidate.allocation_id)
    }
}

pub(crate) fn deallocate(allocation: &AllocationRecord) {
    let layout =
        Layout::from_size_align(allocation.size.max(1), allocation.align).unwrap_or_else(|_| {
            panic!(
                "invalid tracked allocation layout: size={} align={}",
                allocation.size, allocation.align
            )
        });
    // SAFETY: every tracked block was created by `alloc_zeroed` with this validated layout.
    // Callers remove the allocation record before the raw address can be reclaimed again.
    unsafe { dealloc(allocation.base as *mut u8, layout) };
}

pub(crate) fn deallocate_all(allocations: &mut HashMap<usize, AllocationRecord>) {
    for (_, allocation) in allocations.drain() {
        deallocate(&allocation);
    }
}
