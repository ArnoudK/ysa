//! C ABI boundary used by generated code.
//!
//! Entry-point pointer validation and ABI conversions live here because
//! generated LLVM code cannot pass Rust references across the boundary.

use std::{
    alloc::{Layout, alloc_zeroed},
    collections::HashMap,
    ffi::c_void,
    ptr,
    sync::{Arc, atomic::Ordering},
};

use super::{
    AllocationRecord, CollectorMarkState, GcRuntime, ROOT_FRAME, RegisteredThread, RootFrame,
    SafepointContext, ThreadRecord, TraceFn, active_safepoint_epoch, calloc,
    capture_registered_roots, collect_concurrently, current_thread, current_thread_id,
    current_thread_runtime, free, mark_edge, maybe_trigger_background_collection,
    runtime_from_handle, set_current_thread, shade_active_edge, start_background_worker,
    stop_background_worker, with_allocations, with_allocations_mut, with_live_ranges,
    with_threads_mut,
};

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
use super::current_safepoint_epoch;

#[unsafe(no_mangle)]
/// Creates a garbage-collector runtime and starts its background worker.
#[must_use]
pub extern "C" fn ysa_gc_runtime_create() -> *mut c_void {
    let runtime = Arc::new(GcRuntime::default());
    start_background_worker(&runtime);
    Arc::into_raw(runtime).cast_mut().cast()
}

#[unsafe(no_mangle)]
/// Stops and destroys a garbage-collector runtime returned by [`ysa_gc_runtime_create`].
///
/// # Panics
///
/// Panics when a spawned thread owned by the runtime has not been joined.
pub extern "C" fn ysa_gc_runtime_destroy(runtime: *mut c_void) {
    if runtime.is_null() {
        return;
    }
    let runtime = runtime.cast::<GcRuntime>();
    // SAFETY: the handle was produced by `Arc::into_raw` in `ysa_gc_runtime_create` and is
    // destroyed only after generated code unregisters the current thread and stops using it.
    let runtime = unsafe { Arc::from_raw(runtime) };
    let spawned = match runtime.spawned_threads.lock() {
        Ok(spawned) => spawned,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert!(
        spawned.is_empty(),
        "ysa GC runtime destroyed with unjoined spawned threads"
    );
    drop(spawned);
    stop_background_worker(&runtime);
}

#[unsafe(no_mangle)]
/// Registers the calling native thread with the supplied garbage collector.
///
/// # Panics
///
/// Panics when `runtime` is null or is not a live runtime handle.
pub extern "C" fn ysa_gc_register_current_thread(runtime: *mut c_void) {
    let runtime = runtime_from_handle(runtime);
    if current_thread().is_some() {
        return;
    }
    let thread_id = runtime.next_thread_id.fetch_add(1, Ordering::Relaxed);
    with_threads_mut(runtime, |threads| {
        threads.insert(thread_id, ThreadRecord::default());
    });
    set_current_thread(Some(RegisteredThread {
        runtime: std::ptr::from_ref(runtime).cast_mut().cast(),
        thread_id,
    }));
}

#[unsafe(no_mangle)]
/// Unregisters the calling native thread from the supplied garbage collector.
///
/// # Panics
///
/// Panics when `runtime` is invalid or differs from the handle used for registration.
pub extern "C" fn ysa_gc_unregister_current_thread(runtime: *mut c_void) {
    let runtime = runtime_from_handle(runtime);
    let Some(thread) = current_thread() else {
        return;
    };
    if !std::ptr::eq(
        thread.runtime.cast_const(),
        std::ptr::from_ref(runtime).cast(),
    ) {
        panic!("ysa GC runtime thread unregister used the wrong allocator handle");
    }
    ROOT_FRAME.with(|top| {
        assert!(
            top.get().is_null(),
            "GC thread unregistered with active root frames"
        );
    });

    let mut thread_record = None;
    with_threads_mut(runtime, |threads| {
        thread_record = threads.remove(&thread.thread_id);
    });
    let Some(record) = thread_record else {
        set_current_thread(None);
        return;
    };

    if record.parked {
        let mut state = match runtime.safepoint.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if state.parked_threads > 0 {
            state.parked_threads -= 1;
        }
        runtime.safepoint_cv.notify_all();
    }

    set_current_thread(None);
}

#[unsafe(no_mangle)]
/// Links a compiler-generated root frame to the registered thread.
///
/// # Panics
///
/// Panics when the generated frame pointer is null.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "the generated C ABI owns this live stack frame"
)]
pub extern "C" fn ysa_gc_root_push(frame: *mut RootFrame) {
    // SAFETY: codegen passes a live stack frame and pops it before returning.
    let frame =
        unsafe { frame.as_mut() }.unwrap_or_else(|| panic!("GC root push received a null frame"));
    if current_thread().is_none() {
        // Native workers without a collector registration cannot own GC roots.
        frame.previous = frame;
        return;
    }
    ROOT_FRAME.with(|top| {
        frame.previous = top.replace(frame);
    });
}

#[unsafe(no_mangle)]
/// Unlinks the most recently pushed compiler-generated root frame.
///
/// # Panics
///
/// Panics when frames are popped in the wrong order.
#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "the generated C ABI owns this live stack frame"
)]
pub extern "C" fn ysa_gc_root_pop(frame: *mut RootFrame) {
    // SAFETY: codegen passes the same live frame that it passed to root_push.
    let frame_ref =
        unsafe { frame.as_ref() }.unwrap_or_else(|| panic!("GC root pop received a null frame"));
    if frame_ref.previous == frame {
        return;
    }
    ROOT_FRAME.with(|top| {
        assert!(
            top.get() == frame,
            "GC root frames must be popped in call order"
        );
        // SAFETY: the top frame is live until this call returns.
        let frame = unsafe { &*frame };
        top.set(frame.previous);
    });
}

#[unsafe(no_mangle)]
/// Reports whether the calling native thread is registered with a YSA collector.
#[must_use]
pub extern "C" fn ysa_gc_current_thread_is_registered() -> u8 {
    u8::from(current_thread().is_some())
}

#[unsafe(no_mangle)]
/// Allocates zeroed, garbage-collected storage with explicit layout and trace metadata.
///
/// Returns null when the layout is invalid or allocation fails.
///
/// # Panics
///
/// Panics when `runtime` is not a live runtime handle.
#[must_use]
pub extern "C" fn ysa_gc_alloc_raw(
    runtime: *mut c_void,
    size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    let runtime = runtime_from_handle(runtime);
    poll_for_requested_collection(runtime);
    allocate_gc_raw(runtime, size, align, trace, element_count)
}

fn allocate_gc_raw(
    runtime: &GcRuntime,
    size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    if !align.is_power_of_two() {
        return std::ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(size.max(1), align) else {
        return std::ptr::null_mut();
    };
    // SAFETY: `layout` is validated above and we immediately track the raw block
    // in the runtime allocation table before exposing it to generated code.
    let raw = unsafe { alloc_zeroed(layout) };
    if raw.is_null() {
        return std::ptr::null_mut();
    }
    let id = runtime.next_allocation_id.fetch_add(1, Ordering::Relaxed);
    maybe_trigger_background_collection(runtime, layout.size());
    with_allocations_mut(runtime, |allocations| {
        allocations.insert(
            id,
            AllocationRecord {
                base: raw as usize,
                size: layout.size(),
                align: layout.align(),
                trace,
                element_count,
            },
        );
        with_live_ranges(runtime, |ranges| {
            let previous = ranges.insert(raw as usize, layout.size());
            assert!(
                previous.is_none(),
                "GC allocation address was already tracked"
            );
        });
    });
    raw.cast()
}

fn poll_for_requested_collection(runtime: &GcRuntime) {
    if active_safepoint_epoch(runtime).is_none() {
        return;
    }
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    // SAFETY: the assembly shim preserves the calling convention while the typed root frame
    // is captured by the collector poll.
    unsafe {
        ysa_gc_safepoint_poll();
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let _ = runtime;
        panic!("native GC safepoint polling is implemented only for x86_64 and aarch64");
    }
}

#[unsafe(no_mangle)]
/// Reallocates garbage-collected storage while preserving the shared byte prefix.
///
/// Returns null when the new allocation fails.
///
/// # Panics
///
/// Panics when `runtime` is not a live runtime handle.
#[must_use]
pub extern "C" fn ysa_gc_realloc_raw(
    runtime: *mut c_void,
    old_ptr: *mut c_void,
    old_size: usize,
    new_size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    let runtime = runtime_from_handle(runtime);
    assert!(
        !old_ptr.is_null() || old_size == 0,
        "GC reallocation cannot copy a nonzero size from a null pointer"
    );
    if !old_ptr.is_null() {
        // Reallocation is infrequent; a direct scan avoids maintaining a second allocation index.
        let old_is_live = with_allocations(runtime, |allocations| {
            allocations.values().any(|allocation| {
                allocation.base == old_ptr as usize && old_size <= allocation.size
            })
        });
        assert!(
            old_is_live,
            "GC reallocation requires a live allocation base and an old size within its bounds"
        );
        // A concurrent mark can run while this native call holds the old pointer. Keep the old
        // block marked until the copy finishes, even when the YSA caller does not use it again.
        shade_active_edge(runtime, old_ptr as usize);
    }
    // Do not poll between reading the old pointer and copying from it. A collector waiting for
    // this thread cannot sweep that block until this call returns to managed code.
    let new_ptr = allocate_gc_raw(runtime, new_size, align, trace, element_count);
    if new_ptr.is_null() {
        return std::ptr::null_mut();
    }
    if !old_ptr.is_null() {
        let copy_size = old_size.min(new_size);
        // SAFETY: both pointers are valid for at least `copy_size` bytes for the purpose of
        // reallocation, and the buffers do not overlap because the destination is freshly allocated.
        unsafe {
            ptr::copy_nonoverlapping(old_ptr.cast::<u8>(), new_ptr.cast::<u8>(), copy_size);
        }
    }
    new_ptr
}

#[unsafe(no_mangle)]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
/// Reallocates C-owned storage while preserving the shared byte prefix.
///
/// Returns null when allocation fails. The old pointer must satisfy the C allocator contract.
#[must_use]
pub extern "C" fn ysa_c_realloc_raw(
    old_ptr: *mut c_void,
    old_size: usize,
    new_size: usize,
    _align: usize,
) -> *mut c_void {
    let alloc_size = new_size.max(1);
    // SAFETY: calling libc `calloc` with validated sizes is the allocator contract for `.c_alloc`.
    let new_ptr = unsafe { calloc(1, alloc_size) };
    if new_ptr.is_null() {
        return std::ptr::null_mut();
    }
    if !old_ptr.is_null() {
        let copy_size = old_size.min(new_size);
        // SAFETY: both pointers are valid for at least `copy_size` bytes for the purpose of
        // reallocation, and the destination is freshly allocated and therefore non-overlapping.
        unsafe {
            ptr::copy_nonoverlapping(old_ptr.cast::<u8>(), new_ptr.cast::<u8>(), copy_size);
            free(old_ptr);
        }
    }
    new_ptr
}

#[unsafe(no_mangle)]
/// Allocates zeroed process-lifetime arena storage.
///
/// Returns null when the requested layout is invalid or allocation fails.
#[must_use]
pub extern "C" fn ysa_arena_alloc_raw(size: usize, align: usize) -> *mut c_void {
    let align = align.max(1).next_power_of_two();
    let Ok(layout) = Layout::from_size_align(size.max(1), align) else {
        return std::ptr::null_mut();
    };
    // SAFETY: arena allocation uses a validated layout and intentionally never deallocates.
    // The current arena policy is process-lifetime storage, so leaking these blocks is the
    // implementation of the policy rather than an accidental leak.
    let raw = unsafe { alloc_zeroed(layout) };
    raw.cast()
}

#[unsafe(no_mangle)]
/// Marks a traced pointer edge during an active garbage-collection cycle.
///
/// # Panics
///
/// Panics when a non-null collector context is not valid for the active collection.
pub extern "C" fn ysa_gc_mark_edge(context: *mut c_void, ptr: *mut c_void) {
    if context.is_null() || ptr.is_null() {
        return;
    }
    let mark_state = context.cast::<CollectorMarkState>();
    // SAFETY: `context` is created by `collect_roots` from a live `CollectorMarkState` and is
    // only used during that collection cycle by YSA-generated trace callbacks.
    let mark_state = unsafe { mark_state.as_ref() }
        .unwrap_or_else(|| panic!("ysa GC mark edge received an invalid collector context"));
    mark_edge(mark_state, ptr as usize);
}

#[unsafe(no_mangle)]
/// Shades a newly stored referent in GC-owned storage during an active mark cycle.
pub extern "C" fn ysa_gc_write_barrier(ptr: *mut c_void, value: *mut c_void) {
    let Some(thread) = current_thread() else {
        // The thread has no collector and therefore cannot own GC roots.
        return;
    };
    let runtime = runtime_from_handle(thread.runtime);
    let active = {
        let guard = match runtime.active_mark.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.clone()
    };
    let Some(active) = active else {
        return;
    };
    let slot = ptr as usize;
    let owned = with_live_ranges(runtime, |ranges| {
        ranges
            .range(..=slot)
            .next_back()
            .is_some_and(|(&base, &size)| slot - base < size)
    });
    if owned {
        mark_edge(&active, value as usize);
    }
}

#[unsafe(no_mangle)]
/// Leaves managed execution after `ysa_gc_safepoint_poll` captured exact roots.
///
/// # Panics
///
/// Panics when the thread is unregistered, has no captured roots, or is already native.
pub extern "C" fn ysa_gc_exit_managed() {
    let runtime = current_thread_runtime();
    let thread_id = current_thread_id()
        .unwrap_or_else(|| panic!("ysa GC managed exit requires a registered thread"));
    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let mut newly_parked = false;
    with_threads_mut(runtime, |threads| {
        let record = threads
            .get_mut(&thread_id)
            .unwrap_or_else(|| panic!("ysa GC managed exit observed a missing thread record"));
        assert!(
            record.context.is_some(),
            "ysa GC managed exit requires an immediately preceding root-capture poll"
        );
        assert!(
            !record.exited,
            "ysa GC thread attempted to exit managed execution twice"
        );
        record.exited = true;
        if state.collector_active && record.local_epoch < state.requested_epoch && !record.parked {
            record.local_epoch = state.requested_epoch;
            record.parked = true;
            newly_parked = true;
        }
    });
    if newly_parked {
        state.parked_threads = state.parked_threads.saturating_add(1);
        runtime.safepoint_cv.notify_all();
    }
}

#[unsafe(no_mangle)]
/// Re-enters managed execution, waiting for a collection that owns the frozen roots.
///
/// # Panics
///
/// Panics when the thread is unregistered or has not exited managed execution.
pub extern "C" fn ysa_gc_enter_managed() {
    let runtime = current_thread_runtime();
    let thread_id = current_thread_id()
        .unwrap_or_else(|| panic!("ysa GC managed entry requires a registered thread"));
    loop {
        let may_enter = {
            let mut may_enter = false;
            with_threads_mut(runtime, |threads| {
                let record = threads.get_mut(&thread_id).unwrap_or_else(|| {
                    panic!("ysa GC managed entry observed a missing thread record")
                });
                assert!(
                    record.exited,
                    "ysa GC thread attempted to enter without exiting"
                );
                if !record.parked {
                    record.exited = false;
                    record.context = None;
                    may_enter = true;
                }
            });
            may_enter
        };
        if may_enter {
            return;
        }
        let mut state = match runtime.safepoint.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        while state.collector_active {
            state = match runtime.safepoint_cv.wait(state) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }
}

#[unsafe(no_mangle)]
/// Begins a call-borrowed unsafe FFI region in which collection is excluded.
///
/// # Panics
///
/// Panics when the thread is unregistered or the active unsafe-call count overflows.
pub extern "C" fn ysa_gc_begin_unsafe_ffi() {
    let runtime = current_thread_runtime();
    let mut state = match runtime.ffi_exclusion.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    while state.collector_active {
        state = match runtime.ffi_exclusion_cv.wait(state) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
    state.unsafe_calls = state
        .unsafe_calls
        .checked_add(1)
        .unwrap_or_else(|| panic!("ysa GC unsafe FFI call count overflowed"));
}

#[unsafe(no_mangle)]
/// Ends a call-borrowed unsafe FFI region and permits pending collection.
///
/// # Panics
///
/// Panics when the thread is unregistered or no unsafe FFI region is active.
pub extern "C" fn ysa_gc_end_unsafe_ffi() {
    let runtime = current_thread_runtime();
    let mut state = match runtime.ffi_exclusion.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert!(
        state.unsafe_calls != 0,
        "ysa GC unsafe FFI region ended without beginning"
    );
    state.unsafe_calls -= 1;
    runtime.ffi_exclusion_cv.notify_all();
}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
#[allow(dead_code)]
unsafe extern "C" {
    fn ysa_gc_collect();
    fn ysa_gc_safepoint_poll();
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_collect() -> usize {
    panic!("native GC collection is currently implemented only for x86_64 and aarch64");
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_safepoint_poll() {
    let _ = current_safepoint_epoch(current_thread_runtime());
}

#[unsafe(no_mangle)]
pub(super) extern "C" fn ysa_gc_collect_impl(context: *const SafepointContext) -> usize {
    let runtime = current_thread_runtime();
    let Some(thread_id) = current_thread_id() else {
        panic!("ysa GC runtime collect requires the current thread to be registered");
    };
    let context = unsafe { context.as_ref() }
        .copied()
        .unwrap_or_else(|| panic!("ysa GC runtime collect received a null safepoint context"));

    let roots = capture_registered_roots();
    with_threads_mut(runtime, |threads| {
        let record = threads
            .get_mut(&thread_id)
            .unwrap_or_else(|| panic!("ysa GC collect observed a missing thread record"));
        record.context = Some(context);
        record.roots = roots;
    });

    collect_concurrently(runtime, Some((thread_id, context)))
}

#[unsafe(no_mangle)]
pub(super) extern "C" fn ysa_gc_safepoint_poll_impl(context: *const SafepointContext) {
    let Some(thread) = current_thread() else {
        // Raw native workers cannot own managed roots and do not participate in collection.
        return;
    };
    let runtime = runtime_from_handle(thread.runtime);
    let thread_id = thread.thread_id;
    let context = unsafe { context.as_ref() }
        .copied()
        .unwrap_or_else(|| panic!("ysa GC poll received a null safepoint context"));
    let roots = capture_registered_roots();

    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let requested_epoch = state.requested_epoch;
    let mut should_park = false;
    with_threads_mut(runtime, |threads| {
        let Some(record) = threads.get_mut(&thread_id) else {
            panic!("ysa GC runtime poll observed a missing registered thread");
        };
        record.context = Some(context);
        record.roots.clone_from(&roots);
        if state.collector_active && record.local_epoch < requested_epoch {
            record.local_epoch = requested_epoch;
            if !record.parked {
                record.parked = true;
                should_park = true;
            }
        }
    });

    if !should_park {
        return;
    }

    state.parked_threads = state.parked_threads.saturating_add(1);
    runtime.safepoint_cv.notify_all();

    while state.collector_active && state.requested_epoch == requested_epoch {
        state = match runtime.safepoint_cv.wait(state) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
}

#[unsafe(no_mangle)]
/// Returns the number of allocations currently registered with the runtime.
///
/// # Panics
///
/// Panics when `runtime` is not a live runtime handle.
#[must_use]
pub extern "C" fn ysa_gc_allocation_count(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), HashMap::len)
}

#[unsafe(no_mangle)]
/// Returns the total byte size of allocations currently registered with the runtime.
///
/// # Panics
///
/// Panics when `runtime` is not a live runtime handle.
#[must_use]
pub extern "C" fn ysa_gc_total_allocation_bytes(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), |allocations| {
        allocations.values().map(|allocation| allocation.size).sum()
    })
}

#[unsafe(no_mangle)]
/// Returns the sum of registered allocation alignments for runtime inspection.
///
/// # Panics
///
/// Panics when `runtime` is not a live runtime handle.
#[must_use]
pub extern "C" fn ysa_gc_registered_alignment_sum(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), |allocations| {
        allocations
            .values()
            .map(|allocation| allocation.align)
            .sum()
    })
}

#[unsafe(no_mangle)]
/// Returns the XOR of registered allocation base addresses for runtime inspection.
///
/// # Panics
///
/// Panics when `runtime` is not a live runtime handle.
#[must_use]
pub extern "C" fn ysa_gc_registered_pointer_xor(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), |allocations| {
        allocations
            .values()
            .fold(0usize, |acc, allocation| acc ^ allocation.base)
    })
}
