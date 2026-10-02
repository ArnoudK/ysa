#![allow(
    unsafe_code,
    reason = "the allocation runtime is the compiler's audited FFI and raw-memory boundary"
)]

//! Native allocation and exact-GC runtime used by generated YSA programs.

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
use std::arch::global_asm;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

#[cfg(target_os = "windows")]
mod windows;

mod allocation;
mod ffi;
mod thread_spawn;
use allocation::{AllocationAddressIndex, AllocationRecord, deallocate, deallocate_all};
pub use ffi::*;

const DEFAULT_GC_TRIGGER_THRESHOLD: usize = 4 * 1024 * 1024;

struct GcRuntime {
    next_allocation_id: AtomicUsize,
    next_thread_id: AtomicUsize,
    allocations: Mutex<HashMap<usize, AllocationRecord>>,
    live_ranges: Mutex<BTreeMap<usize, usize>>,
    threads: Mutex<HashMap<usize, ThreadRecord>>,
    spawned_threads: Mutex<HashMap<u64, JoinHandle<()>>>,
    collection_lock: Mutex<()>,
    ffi_exclusion: Mutex<FfiExclusionState>,
    ffi_exclusion_cv: Condvar,
    active_mark: Mutex<Option<Arc<CollectorMarkState>>>,
    safepoint: Mutex<SafepointState>,
    safepoint_cv: Condvar,
    total_allocated: AtomicUsize,
    allocation_trigger_bytes: AtomicUsize,
    gc_trigger_threshold: AtomicUsize,
    background_requested: Mutex<bool>,
    background_cv: Condvar,
    background_shutdown: AtomicBool,
    background_worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for GcRuntime {
    fn default() -> Self {
        Self {
            next_allocation_id: AtomicUsize::new(0),
            next_thread_id: AtomicUsize::new(0),
            allocations: Mutex::new(HashMap::new()),
            live_ranges: Mutex::new(BTreeMap::new()),
            threads: Mutex::new(HashMap::new()),
            spawned_threads: Mutex::new(HashMap::new()),
            collection_lock: Mutex::new(()),
            ffi_exclusion: Mutex::new(FfiExclusionState::default()),
            ffi_exclusion_cv: Condvar::new(),
            active_mark: Mutex::new(None),
            safepoint: Mutex::new(SafepointState::default()),
            safepoint_cv: Condvar::new(),
            total_allocated: AtomicUsize::new(0),
            allocation_trigger_bytes: AtomicUsize::new(0),
            gc_trigger_threshold: AtomicUsize::new(DEFAULT_GC_TRIGGER_THRESHOLD),
            background_requested: Mutex::new(false),
            background_cv: Condvar::new(),
            background_shutdown: AtomicBool::new(false),
            background_worker: Mutex::new(None),
        }
    }
}

impl Drop for GcRuntime {
    fn drop(&mut self) {
        let allocations = match self.allocations.get_mut() {
            Ok(allocations) => allocations,
            Err(poisoned) => poisoned.into_inner(),
        };
        deallocate_all(allocations);
    }
}

// The visitor is supplied by the collector; generated type metadata has no runtime symbols.
type TraceVisitFn = extern "C" fn(*mut c_void, *mut c_void);
type TraceFn = unsafe extern "C" fn(*mut c_void, usize, *mut c_void, TraceVisitFn);

#[repr(C)]
/// One compiler-generated, typed local root slot.
pub struct RootSlot {
    base: *mut c_void,
    trace: Option<TraceFn>,
    active: usize,
}

#[repr(C)]
/// A stack-owned chain node holding a function's root slots.
pub struct RootFrame {
    previous: *mut RootFrame,
    slots: *const RootSlot,
    count: usize,
}

unsafe extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

struct CollectorMarkState {
    allocations: HashMap<usize, AllocationRecord>,
    address_index: AllocationAddressIndex,
    marked: Mutex<HashSet<usize>>,
    worklist: Mutex<Vec<usize>>,
}

impl CollectorMarkState {
    fn new(allocations: HashMap<usize, AllocationRecord>) -> Self {
        let address_index = AllocationAddressIndex::new(&allocations);
        Self {
            allocations,
            address_index,
            marked: Mutex::new(HashSet::new()),
            worklist: Mutex::new(Vec::new()),
        }
    }
}

#[derive(Clone, Default)]
struct ThreadRecord {
    parked: bool,
    exited: bool,
    local_epoch: usize,
    context: Option<SafepointContext>,
    roots: Vec<usize>,
}

#[derive(Clone, Copy, Default)]
struct SafepointState {
    requested_epoch: usize,
    parked_threads: usize,
    collector_active: bool,
}

#[derive(Default)]
struct FfiExclusionState {
    unsafe_calls: usize,
    collector_active: bool,
}

struct CollectionPermission<'a> {
    runtime: &'a GcRuntime,
}

impl Drop for CollectionPermission<'_> {
    fn drop(&mut self) {
        let mut state = match self.runtime.ffi_exclusion.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert!(
            state.collector_active,
            "GC collection permission was released twice"
        );
        state.collector_active = false;
        self.runtime.ffi_exclusion_cv.notify_all();
    }
}

#[cfg(target_arch = "x86_64")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SafepointContext {
    rax: usize,
    rbx: usize,
    rcx: usize,
    rdx: usize,
    rsi: usize,
    rdi: usize,
    rbp: usize,
    rsp: usize,
    r8: usize,
    r9: usize,
    r10: usize,
    r11: usize,
    r12: usize,
    r13: usize,
    r14: usize,
    r15: usize,
    return_address: usize,
}

#[cfg(target_arch = "aarch64")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct SafepointContext {
    x0: usize,
    x1: usize,
    x2: usize,
    x3: usize,
    x4: usize,
    x5: usize,
    x6: usize,
    x7: usize,
    x8: usize,
    x9: usize,
    x10: usize,
    x11: usize,
    x12: usize,
    x13: usize,
    x14: usize,
    x15: usize,
    x16: usize,
    x17: usize,
    x18: usize,
    x19: usize,
    x20: usize,
    x21: usize,
    x22: usize,
    x23: usize,
    x24: usize,
    x25: usize,
    x26: usize,
    x27: usize,
    x28: usize,
    x29: usize,
    x30: usize,
    sp: usize,
    return_address: usize,
}

#[derive(Clone, Copy)]
struct RegisteredThread {
    runtime: *mut c_void,
    thread_id: usize,
}

thread_local! {
    static REGISTERED_THREAD: Cell<Option<RegisteredThread>> = const { Cell::new(None) };
    static ROOT_FRAME: Cell<*mut RootFrame> = const { Cell::new(std::ptr::null_mut()) };
}

extern "C" fn record_typed_root(context: *mut c_void, value: *mut c_void) {
    if !value.is_null() {
        // SAFETY: capture_registered_roots supplies its live Vec as the callback context.
        unsafe { &mut *context.cast::<Vec<usize>>() }.push(value as usize);
    }
}

fn capture_registered_roots() -> Vec<usize> {
    ROOT_FRAME.with(|top| {
        let mut roots = Vec::new();
        let mut frame = top.get();
        let mut depth = 0usize;
        while !frame.is_null() {
            assert!(depth < 4096, "GC root frame chain exceeds 4096 frames");
            // SAFETY: generated functions push stack-owned frames and pop them before return.
            let current = unsafe { &*frame };
            assert!(
                current.count == 0 || !current.slots.is_null(),
                "GC root frame has null slots"
            );
            let slots = if current.count == 0 {
                &[][..]
            } else {
                // SAFETY: the generated frame owns exactly `count` initialized slots.
                unsafe { std::slice::from_raw_parts(current.slots, current.count) }
            };
            for slot in slots {
                if slot.active != 0
                    && let Some(trace) = slot.trace
                {
                    // SAFETY: an active slot is initialized storage of the exact type for
                    // which codegen produced `trace`. The owning thread is stopped here.
                    unsafe {
                        trace(
                            slot.base,
                            1,
                            std::ptr::from_mut(&mut roots).cast(),
                            record_typed_root,
                        );
                    }
                }
            }
            frame = current.previous;
            depth += 1;
        }
        roots
    })
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
global_asm!(
    r#"
    .global ysa_gc_collect
    .type ysa_gc_collect,@function
ysa_gc_collect:
    .cfi_startproc
    sub rsp, 168
    .cfi_def_cfa_offset 176
    .cfi_offset rbx, -168
    .cfi_offset rbp, -128
    .cfi_offset r12, -80
    .cfi_offset r13, -72
    .cfi_offset r14, -64
    .cfi_offset r15, -56
    mov [rsp + 0], rax
    mov [rsp + 8], rbx
    mov [rsp + 16], rcx
    mov [rsp + 24], rdx
    mov [rsp + 32], rsi
    mov [rsp + 40], rdi
    mov [rsp + 48], rbp
    lea rax, [rsp + 176]
    mov [rsp + 56], rax
    mov [rsp + 64], r8
    mov [rsp + 72], r9
    mov [rsp + 80], r10
    mov [rsp + 88], r11
    mov [rsp + 96], r12
    mov [rsp + 104], r13
    mov [rsp + 112], r14
    mov [rsp + 120], r15
    mov rax, [rsp + 168]
    mov [rsp + 128], rax
    lea rdi, [rsp]
    call ysa_gc_collect_impl
    mov rbx, [rsp + 8]
    mov rbp, [rsp + 48]
    mov r12, [rsp + 96]
    mov r13, [rsp + 104]
    mov r14, [rsp + 112]
    mov r15, [rsp + 120]
    add rsp, 168
    .cfi_def_cfa_offset 8
    ret
    .cfi_endproc

    .global ysa_gc_safepoint_poll
    .type ysa_gc_safepoint_poll,@function
ysa_gc_safepoint_poll:
    .cfi_startproc
    sub rsp, 168
    .cfi_def_cfa_offset 176
    .cfi_offset rbx, -168
    .cfi_offset rbp, -128
    .cfi_offset r12, -80
    .cfi_offset r13, -72
    .cfi_offset r14, -64
    .cfi_offset r15, -56
    mov [rsp + 0], rax
    mov [rsp + 8], rbx
    mov [rsp + 16], rcx
    mov [rsp + 24], rdx
    mov [rsp + 32], rsi
    mov [rsp + 40], rdi
    mov [rsp + 48], rbp
    lea rax, [rsp + 176]
    mov [rsp + 56], rax
    mov [rsp + 64], r8
    mov [rsp + 72], r9
    mov [rsp + 80], r10
    mov [rsp + 88], r11
    mov [rsp + 96], r12
    mov [rsp + 104], r13
    mov [rsp + 112], r14
    mov [rsp + 120], r15
    mov rax, [rsp + 168]
    mov [rsp + 128], rax
    lea rdi, [rsp]
    call ysa_gc_safepoint_poll_impl
    mov rbx, [rsp + 8]
    mov rbp, [rsp + 48]
    mov r12, [rsp + 96]
    mov r13, [rsp + 104]
    mov r14, [rsp + 112]
    mov r15, [rsp + 120]
    add rsp, 168
    .cfi_def_cfa_offset 8
    ret
    .cfi_endproc
"#
);

#[cfg(target_os = "windows")]
global_asm!(include_str!("safepoint_windows_x86_64.s"));

#[cfg(target_arch = "aarch64")]
global_asm!(
    r#"
    .global ysa_gc_collect
    .type ysa_gc_collect,%function
ysa_gc_collect:
    .cfi_startproc
    sub sp, sp, #272
    .cfi_def_cfa_offset 272
    .cfi_offset x19, -120
    .cfi_offset x20, -112
    .cfi_offset x21, -104
    .cfi_offset x22, -96
    .cfi_offset x23, -88
    .cfi_offset x24, -80
    .cfi_offset x25, -72
    .cfi_offset x26, -64
    .cfi_offset x27, -56
    .cfi_offset x28, -48
    .cfi_offset x29, -40
    .cfi_offset x30, -32
    str x0, [sp, #0]
    str x1, [sp, #8]
    str x2, [sp, #16]
    str x3, [sp, #24]
    str x4, [sp, #32]
    str x5, [sp, #40]
    str x6, [sp, #48]
    str x7, [sp, #56]
    str x8, [sp, #64]
    str x9, [sp, #72]
    str x10, [sp, #80]
    str x11, [sp, #88]
    str x12, [sp, #96]
    str x13, [sp, #104]
    str x14, [sp, #112]
    str x15, [sp, #120]
    str x16, [sp, #128]
    str x17, [sp, #136]
    str x18, [sp, #144]
    str x19, [sp, #152]
    str x20, [sp, #160]
    str x21, [sp, #168]
    str x22, [sp, #176]
    str x23, [sp, #184]
    str x24, [sp, #192]
    str x25, [sp, #200]
    str x26, [sp, #208]
    str x27, [sp, #216]
    str x28, [sp, #224]
    str x29, [sp, #232]
    str x30, [sp, #240]
    add x9, sp, #272
    str x9, [sp, #248]
    str x30, [sp, #256]
    mov x0, sp
    bl ysa_gc_collect_impl
    ldr x19, [sp, #152]
    ldr x20, [sp, #160]
    ldr x21, [sp, #168]
    ldr x22, [sp, #176]
    ldr x23, [sp, #184]
    ldr x24, [sp, #192]
    ldr x25, [sp, #200]
    ldr x26, [sp, #208]
    ldr x27, [sp, #216]
    ldr x28, [sp, #224]
    ldr x29, [sp, #232]
    ldr x30, [sp, #240]
    add sp, sp, #272
    .cfi_def_cfa_offset 0
    ret
    .cfi_endproc

    .global ysa_gc_safepoint_poll
    .type ysa_gc_safepoint_poll,%function
ysa_gc_safepoint_poll:
    .cfi_startproc
    sub sp, sp, #272
    .cfi_def_cfa_offset 272
    .cfi_offset x19, -120
    .cfi_offset x20, -112
    .cfi_offset x21, -104
    .cfi_offset x22, -96
    .cfi_offset x23, -88
    .cfi_offset x24, -80
    .cfi_offset x25, -72
    .cfi_offset x26, -64
    .cfi_offset x27, -56
    .cfi_offset x28, -48
    .cfi_offset x29, -40
    .cfi_offset x30, -32
    str x0, [sp, #0]
    str x1, [sp, #8]
    str x2, [sp, #16]
    str x3, [sp, #24]
    str x4, [sp, #32]
    str x5, [sp, #40]
    str x6, [sp, #48]
    str x7, [sp, #56]
    str x8, [sp, #64]
    str x9, [sp, #72]
    str x10, [sp, #80]
    str x11, [sp, #88]
    str x12, [sp, #96]
    str x13, [sp, #104]
    str x14, [sp, #112]
    str x15, [sp, #120]
    str x16, [sp, #128]
    str x17, [sp, #136]
    str x18, [sp, #144]
    str x19, [sp, #152]
    str x20, [sp, #160]
    str x21, [sp, #168]
    str x22, [sp, #176]
    str x23, [sp, #184]
    str x24, [sp, #192]
    str x25, [sp, #200]
    str x26, [sp, #208]
    str x27, [sp, #216]
    str x28, [sp, #224]
    str x29, [sp, #232]
    str x30, [sp, #240]
    add x9, sp, #272
    str x9, [sp, #248]
    str x30, [sp, #256]
    mov x0, sp
    bl ysa_gc_safepoint_poll_impl
    ldr x19, [sp, #152]
    ldr x20, [sp, #160]
    ldr x21, [sp, #168]
    ldr x22, [sp, #176]
    ldr x23, [sp, #184]
    ldr x24, [sp, #192]
    ldr x25, [sp, #200]
    ldr x26, [sp, #208]
    ldr x27, [sp, #216]
    ldr x28, [sp, #224]
    ldr x29, [sp, #232]
    ldr x30, [sp, #240]
    add sp, sp, #272
    .cfi_def_cfa_offset 0
    ret
    .cfi_endproc
"#
);

fn runtime_from_handle(handle: *mut c_void) -> &'static GcRuntime {
    let runtime = handle.cast::<GcRuntime>().cast_const();
    // SAFETY: native entry creates a boxed runtime handle and keeps it alive until after
    // generated code unregisters the current thread and destroys the runtime.
    unsafe { runtime.as_ref() }
        .unwrap_or_else(|| panic!("ysa GC runtime received a null allocator handle"))
}

fn with_allocations<R>(
    runtime: &GcRuntime,
    f: impl FnOnce(&HashMap<usize, AllocationRecord>) -> R,
) -> R {
    let guard = match runtime.allocations.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&guard)
}

fn with_allocations_mut<R>(
    runtime: &GcRuntime,
    f: impl FnOnce(&mut HashMap<usize, AllocationRecord>) -> R,
) -> R {
    let mut guard = match runtime.allocations.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&mut guard)
}

fn with_threads<R>(runtime: &GcRuntime, f: impl FnOnce(&HashMap<usize, ThreadRecord>) -> R) -> R {
    let guard = match runtime.threads.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&guard)
}

fn with_threads_mut<R>(
    runtime: &GcRuntime,
    f: impl FnOnce(&mut HashMap<usize, ThreadRecord>) -> R,
) -> R {
    let mut guard = match runtime.threads.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&mut guard)
}

fn current_thread() -> Option<RegisteredThread> {
    REGISTERED_THREAD.with(Cell::get)
}

fn set_current_thread(thread: Option<RegisteredThread>) {
    REGISTERED_THREAD.with(|slot| slot.set(thread));
}

fn current_thread_id() -> Option<usize> {
    current_thread().map(|thread| thread.thread_id)
}

fn current_thread_runtime() -> &'static GcRuntime {
    let Some(thread) = current_thread() else {
        panic!("ysa GC runtime requires the current thread to be registered")
    };
    runtime_from_handle(thread.runtime)
}

fn registered_thread_count(runtime: &GcRuntime) -> usize {
    with_threads(runtime, HashMap::len)
}

#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
fn current_safepoint_epoch(runtime: &GcRuntime) -> usize {
    let guard = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.requested_epoch
}

fn active_safepoint_epoch(runtime: &GcRuntime) -> Option<usize> {
    let guard = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.collector_active.then_some(guard.requested_epoch)
}

fn shade_active_edge(runtime: &GcRuntime, value: usize) {
    let mark_state = {
        let active = match runtime.active_mark.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        active.clone()
    };
    if let Some(mark_state) = mark_state {
        mark_edge(&mark_state, value);
    }
}

fn with_live_ranges<R>(runtime: &GcRuntime, f: impl FnOnce(&mut BTreeMap<usize, usize>) -> R) -> R {
    let mut ranges = match runtime.live_ranges.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    f(&mut ranges)
}

fn request_background_collection(runtime: &GcRuntime) {
    let mut requested = match runtime.background_requested.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *requested = true;
    runtime.background_cv.notify_one();
}

fn maybe_trigger_background_collection(runtime: &GcRuntime, allocated_size: usize) {
    runtime
        .total_allocated
        .fetch_add(allocated_size, Ordering::Relaxed);
    let previous = runtime
        .allocation_trigger_bytes
        .fetch_add(allocated_size, Ordering::Relaxed);
    let threshold = runtime.gc_trigger_threshold.load(Ordering::Relaxed);
    if threshold > 0 && previous.saturating_add(allocated_size) >= threshold {
        runtime.allocation_trigger_bytes.store(0, Ordering::Relaxed);
        request_background_collection(runtime);
    }
}

fn start_background_worker(runtime: &Arc<GcRuntime>) {
    let worker_runtime = Arc::clone(runtime);
    let handle = thread::spawn(move || background_worker_loop(&worker_runtime));
    let mut worker = match runtime.background_worker.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *worker = Some(handle);
}

fn stop_background_worker(runtime: &GcRuntime) {
    runtime.background_shutdown.store(true, Ordering::Release);
    wake_shutdown_waiters(&runtime.background_requested, &runtime.background_cv);
    wake_shutdown_waiters(&runtime.safepoint, &runtime.safepoint_cv);
    wake_shutdown_waiters(&runtime.ffi_exclusion, &runtime.ffi_exclusion_cv);
    let handle = {
        let mut worker = match runtime.background_worker.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        worker.take()
    };
    if let Some(handle) = handle
        && handle.join().is_err()
    {
        panic!("ysa GC background worker panicked");
    }
}

fn wake_shutdown_waiters<T>(state: &Mutex<T>, condition: &Condvar) {
    // A waiter can check shutdown just before entering wait. Taking its mutex
    // prevents the notification from being lost between that check and sleep.
    let _state = match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    condition.notify_all();
}

fn background_worker_loop(runtime: &GcRuntime) {
    loop {
        let mut requested = match runtime.background_requested.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        while !*requested && !runtime.background_shutdown.load(Ordering::Acquire) {
            requested = match runtime.background_cv.wait(requested) {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
        if runtime.background_shutdown.load(Ordering::Acquire) {
            return;
        }
        *requested = false;
        drop(requested);

        collect_from_background(runtime);
    }
}

fn request_safepoint(runtime: &GcRuntime) -> usize {
    let epoch = {
        let mut state = match runtime.safepoint.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        assert!(
            !state.collector_active,
            "ysa GC runtime does not support nested collections"
        );
        state.collector_active = true;
        state.requested_epoch = state.requested_epoch.saturating_add(1);
        state.requested_epoch
    };
    let mut newly_parked = 0usize;
    with_threads_mut(runtime, |threads| {
        for record in threads.values_mut() {
            assert!(
                !record.parked || record.local_epoch == epoch,
                "GC thread remained parked at epoch {} after safepoint {}",
                record.local_epoch,
                epoch.saturating_sub(1),
            );
            if record.exited && !record.parked {
                assert!(
                    record.context.is_some(),
                    "exited GC thread is missing its frozen root context"
                );
                record.parked = true;
                record.local_epoch = epoch;
                newly_parked = newly_parked.saturating_add(1);
            }
        }
    });
    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    state.parked_threads = state.parked_threads.saturating_add(newly_parked);
    runtime.safepoint_cv.notify_all();
    epoch
}

fn await_all_threads_parked(
    runtime: &GcRuntime,
    epoch: usize,
    requesting_thread: usize,
    context: SafepointContext,
) {
    let thread_count = registered_thread_count(runtime);
    if thread_count == 0 {
        return;
    }

    let mut parked_self = false;
    with_threads_mut(runtime, |threads| {
        let Some(record) = threads.get_mut(&requesting_thread) else {
            panic!("ysa GC runtime collect requested by an unregistered thread");
        };
        if record.parked {
            record.context = Some(context);
        } else {
            record.parked = true;
            record.local_epoch = epoch;
            record.context = Some(context);
            parked_self = true;
        }
    });

    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if parked_self {
        state.parked_threads = state.parked_threads.saturating_add(1);
    }
    runtime.safepoint_cv.notify_all();

    while state.parked_threads < thread_count {
        state = match runtime.safepoint_cv.wait(state) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
}

fn await_all_threads_parked_by_background(runtime: &GcRuntime) -> bool {
    let thread_count = registered_thread_count(runtime);
    if thread_count == 0 {
        return true;
    }

    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    while state.parked_threads < thread_count {
        if runtime.background_shutdown.load(Ordering::Acquire) {
            return false;
        }
        state = match runtime.safepoint_cv.wait(state) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
    true
}

fn release_safepoint(runtime: &GcRuntime, epoch: usize) {
    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    with_threads_mut(runtime, |threads| {
        for record in threads.values_mut() {
            if record.local_epoch == epoch {
                record.parked = false;
                // A native-boundary poll may rendezvous with this collection before its
                // immediately following managed-exit hook runs. Retain that exact captured
                // context so the exit can publish it after the collector releases the thread.
            }
        }
    });
    state.parked_threads = 0;
    state.collector_active = false;
    runtime.safepoint_cv.notify_all();
}

fn collect_from_background(runtime: &GcRuntime) -> usize {
    collect_concurrently(runtime, None)
}

fn collect_concurrently(
    runtime: &GcRuntime,
    requesting_thread: Option<(usize, SafepointContext)>,
) -> usize {
    let _collection = loop {
        match runtime.collection_lock.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                if let Some((_, context)) = requesting_thread {
                    // A background cycle may already own the collection lock and be waiting for
                    // this mutator. Enter its rendezvous directly; waiting for the mutex first
                    // would deadlock the collector and the mutator.
                    ysa_gc_safepoint_poll_impl(std::ptr::from_ref(&context));
                } else {
                    thread::yield_now();
                }
            }
        }
    };
    let Some(_permission) = acquire_collection_permission(runtime) else {
        return 0;
    };
    let mark_state = Arc::new(CollectorMarkState::new(with_allocations(
        runtime,
        Clone::clone,
    )));

    let initial_epoch = request_safepoint(runtime);
    let rendezvous_complete = match requesting_thread {
        Some((thread_id, context)) => {
            await_all_threads_parked(runtime, initial_epoch, thread_id, context);
            true
        }
        None => await_all_threads_parked_by_background(runtime),
    };
    if !rendezvous_complete || runtime.background_shutdown.load(Ordering::Acquire) {
        release_safepoint(runtime, initial_epoch);
        return 0;
    }
    publish_active_mark(runtime, Arc::clone(&mark_state));
    collect_parked_roots(runtime, &mark_state);
    release_safepoint(runtime, initial_epoch);

    trace_marked_allocations(&mark_state);

    let final_epoch = request_safepoint(runtime);
    let final_rendezvous_complete = match requesting_thread {
        Some((thread_id, context)) => {
            await_all_threads_parked(runtime, final_epoch, thread_id, context);
            true
        }
        None => await_all_threads_parked_by_background(runtime),
    };
    if !final_rendezvous_complete || runtime.background_shutdown.load(Ordering::Acquire) {
        clear_active_mark(runtime);
        release_safepoint(runtime, final_epoch);
        return 0;
    }
    collect_parked_roots(runtime, &mark_state);
    trace_marked_allocations(&mark_state);
    clear_active_mark(runtime);
    let marked = match mark_state.marked.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let reclaimed = sweep_cycle_snapshot(runtime, &mark_state.allocations, &marked);
    release_safepoint(runtime, final_epoch);
    reclaimed
}

fn acquire_collection_permission(runtime: &GcRuntime) -> Option<CollectionPermission<'_>> {
    let mut state = match runtime.ffi_exclusion.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    while state.unsafe_calls != 0 && !runtime.background_shutdown.load(Ordering::Acquire) {
        state = match runtime.ffi_exclusion_cv.wait(state) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
    if runtime.background_shutdown.load(Ordering::Acquire) {
        return None;
    }
    assert!(
        !state.collector_active,
        "two collectors entered the FFI exclusion gate"
    );
    state.collector_active = true;
    Some(CollectionPermission { runtime })
}

fn publish_active_mark(runtime: &GcRuntime, mark_state: Arc<CollectorMarkState>) {
    let mut active = match runtime.active_mark.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert!(
        active.is_none(),
        "ysa GC attempted to publish two active mark cycles"
    );
    *active = Some(mark_state);
}

fn clear_active_mark(runtime: &GcRuntime) {
    let mut active = match runtime.active_mark.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *active = None;
}

fn collect_parked_roots(runtime: &GcRuntime, mark_state: &CollectorMarkState) {
    let mut roots = Vec::new();
    with_threads(runtime, |threads| {
        for record in threads.values() {
            if !record.parked {
                continue;
            }
            assert!(
                record.context.is_some(),
                "parked thread is missing a safepoint context"
            );
            roots.extend(record.roots.iter().copied());
        }
    });
    for root in roots {
        mark_edge(mark_state, root);
    }
}

fn trace_marked_allocations(mark_state: &CollectorMarkState) {
    loop {
        let allocation_id = {
            let mut worklist = match mark_state.worklist.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            worklist.pop()
        };
        let Some(allocation_id) = allocation_id else {
            return;
        };
        let allocation = mark_state
            .allocations
            .get(&allocation_id)
            .cloned()
            .unwrap_or_else(|| {
                panic!("collector worklist referenced unknown allocation `{allocation_id}`")
            });
        let Some(trace) = allocation.trace else {
            continue;
        };
        let context = std::ptr::from_ref(mark_state).cast_mut().cast::<c_void>();
        // SAFETY: the trace callback is generated by YSA codegen for the exact allocated element
        // type. The base pointer and element count are the values recorded when this allocation
        // was created, and `context` remains valid for the duration of collection.
        unsafe {
            trace(
                allocation.base as *mut c_void,
                allocation.element_count,
                context,
                ysa_gc_mark_edge,
            );
        }
    }
}

fn sweep_cycle_snapshot(
    runtime: &GcRuntime,
    snapshot: &HashMap<usize, AllocationRecord>,
    marked: &HashSet<usize>,
) -> usize {
    let mut reclaimed = 0usize;
    with_allocations_mut(runtime, |allocations| {
        allocations.retain(|allocation_id, allocation| {
            if !snapshot.contains_key(allocation_id) || marked.contains(allocation_id) {
                true
            } else {
                reclaimed += 1;
                with_live_ranges(runtime, |ranges| {
                    ranges.remove(&allocation.base);
                });
                deallocate(allocation);
                false
            }
        });
    });
    reclaimed
}

fn mark_edge(mark_state: &CollectorMarkState, root: usize) {
    let Some(allocation_id) = mark_state.address_index.allocation_containing(root) else {
        return;
    };
    let inserted = {
        let mut marked = match mark_state.marked.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        marked.insert(allocation_id)
    };
    if inserted {
        let mut worklist = match mark_state.worklist.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        worklist.push(allocation_id);
    }
}

#[cfg(test)]
mod tests;
