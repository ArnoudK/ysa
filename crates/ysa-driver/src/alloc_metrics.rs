use std::{
    alloc::{GlobalAlloc, Layout},
    sync::atomic::{AtomicU64, Ordering},
};

static ALLOCATION_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocationMetrics {
    pub allocation_count: u64,
    pub allocated_bytes: u64,
}

pub struct CountingAllocator<A> {
    inner: A,
}

impl<A> CountingAllocator<A> {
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
            ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: caller upholds the `GlobalAlloc::dealloc` contract; this
        // wrapper forwards the same pointer and layout to the wrapped allocator.
        unsafe { self.inner.dealloc(ptr, layout) };
    }
}

pub fn allocation_metrics() -> AllocationMetrics {
    AllocationMetrics {
        allocation_count: ALLOCATION_COUNT.load(Ordering::Relaxed),
        allocated_bytes: ALLOCATED_BYTES.load(Ordering::Relaxed),
    }
}

impl AllocationMetrics {
    pub fn delta_since(self, before: AllocationMetrics) -> AllocationMetrics {
        AllocationMetrics {
            allocation_count: self
                .allocation_count
                .saturating_sub(before.allocation_count),
            allocated_bytes: self.allocated_bytes.saturating_sub(before.allocated_bytes),
        }
    }
}
