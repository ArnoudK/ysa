#![allow(
    unsafe_code,
    reason = "audited GlobalAlloc forwarding shim; every unsafe operation documents its contract"
)]

use std::{
    alloc::{GlobalAlloc, Layout},
    sync::atomic::{AtomicU64, Ordering},
};

static ALLOCATION_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Driver representation of `AllocationMetrics`.
pub struct AllocationMetrics {
    /// The `allocation_count` component.
    pub allocation_count: u64,
    /// The `allocated_bytes` component.
    pub allocated_bytes: u64,
}

/// Driver representation of `CountingAllocator`.
pub struct CountingAllocator<A> {
    inner: A,
}

impl<A> CountingAllocator<A> {
    /// Driver constant `fn`.
    #[must_use]
    pub const fn new(inner: A) -> Self {
        Self { inner }
    }
}

// SAFETY: this wrapper forwards allocation and deallocation to the wrapped global
// allocator and only records atomic counters around those calls.
unsafe impl<A: GlobalAlloc> GlobalAlloc for CountingAllocator<A> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: caller upholds the `GlobalAlloc::alloc` contract; this wrapper
        // forwards the same layout to the wrapped allocator.
        let ptr = unsafe { self.inner.alloc(layout) };
        if !ptr.is_null() {
            ALLOCATION_COUNT.fetch_add(1, Ordering::Relaxed);
            let Ok(size) = u64::try_from(layout.size()) else {
                panic!("allocation size does not fit the metrics counter");
            };
            ALLOCATED_BYTES.fetch_add(size, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: caller upholds the `GlobalAlloc::dealloc` contract; this
        // wrapper forwards the same pointer and layout to the wrapped allocator.
        unsafe { self.inner.dealloc(ptr, layout) };
    }
}

/// Performs the driver `allocation_metrics` operation.
pub fn allocation_metrics() -> AllocationMetrics {
    AllocationMetrics {
        allocation_count: ALLOCATION_COUNT.load(Ordering::Relaxed),
        allocated_bytes: ALLOCATED_BYTES.load(Ordering::Relaxed),
    }
}

impl AllocationMetrics {
    /// Performs the driver `delta_since` operation.
    #[must_use]
    pub fn delta_since(self, before: AllocationMetrics) -> AllocationMetrics {
        AllocationMetrics {
            allocation_count: self
                .allocation_count
                .saturating_sub(before.allocation_count),
            allocated_bytes: self.allocated_bytes.saturating_sub(before.allocated_bytes),
        }
    }
}
