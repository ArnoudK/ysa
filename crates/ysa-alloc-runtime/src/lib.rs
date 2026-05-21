use std::alloc::{Layout, alloc_zeroed, dealloc};
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
use std::arch::global_asm;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

const CARD_SIZE: usize = 512;
const CARDS_PER_BYTE: usize = 8;
const GC_HEAP_CAPACITY: usize = 64 * 1024 * 1024;
const CARD_TABLE_SIZE: usize = (GC_HEAP_CAPACITY / CARD_SIZE + 7) / 8;
const DEFAULT_GC_TRIGGER_THRESHOLD: usize = 4 * 1024 * 1024;

struct GcRuntime {
    next_allocation_id: AtomicUsize,
    next_thread_id: AtomicUsize,
    allocations: Mutex<HashMap<usize, AllocationRecord>>,
    threads: Mutex<HashMap<usize, ThreadRecord>>,
    safepoint: Mutex<SafepointState>,
    safepoint_cv: Condvar,
    executable: OnceLock<Option<ExecutableImage>>,
    card_table: Mutex<[u8; CARD_TABLE_SIZE]>,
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
            threads: Mutex::new(HashMap::new()),
            safepoint: Mutex::new(SafepointState::default()),
            safepoint_cv: Condvar::new(),
            executable: OnceLock::new(),
            card_table: Mutex::new([0u8; CARD_TABLE_SIZE]),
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

#[derive(Clone)]
struct AllocationRecord {
    base: usize,
    size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
}

type TraceFn = unsafe extern "C" fn(*mut c_void, usize, *mut c_void);

unsafe extern "C" {
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

struct CollectorMarkState {
    allocations: HashMap<usize, AllocationRecord>,
    marked: HashSet<usize>,
    worklist: Vec<usize>,
}

#[derive(Clone, Copy, Default)]
struct ThreadRecord {
    parked: bool,
    local_epoch: usize,
    context: Option<SafepointContext>,
}

#[derive(Clone, Copy, Default)]
struct SafepointState {
    requested_epoch: usize,
    parked_threads: usize,
    collector_active: bool,
}

#[derive(Clone, Debug)]
struct StackMapSection {
    load_bias: usize,
    functions: Vec<StackMapFunction>,
    constants: Vec<u64>,
    records: Vec<StackMapRecord>,
}

struct ExecutableImage {
    stack_maps: Option<StackMapSection>,
}

#[derive(Clone, Copy, Debug)]
struct StackMapFunction {
    address: u64,
    stack_size: u64,
    record_count: u64,
}

#[derive(Clone, Debug)]
struct StackMapRecord {
    instruction_offset: u32,
    locations: Vec<StackMapLocation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StackMapLocationKind {
    Register,
    Direct,
    Indirect,
    Constant,
    ConstIndex,
}

#[derive(Clone, Copy, Debug)]
struct StackMapLocation {
    kind: StackMapLocationKind,
    dwarf_reg_num: u16,
    offset_or_small_constant: i32,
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
}

#[cfg(target_arch = "x86_64")]
global_asm!(
    r#"
    .global ysa_gc_collect
    .type ysa_gc_collect,@function
ysa_gc_collect:
    sub rsp, 168
    mov [rsp + 0], rax
    mov [rsp + 8], rbx
    mov [rsp + 16], rcx
    mov [rsp + 24], rdx
    mov [rsp + 32], rsi
    mov [rsp + 40], rdi
    mov [rsp + 48], rbp
    lea rax, [rsp + 168]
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
    ret

    .global ysa_gc_safepoint_poll
    .type ysa_gc_safepoint_poll,@function
ysa_gc_safepoint_poll:
    sub rsp, 168
    mov [rsp + 0], rax
    mov [rsp + 8], rbx
    mov [rsp + 16], rcx
    mov [rsp + 24], rdx
    mov [rsp + 32], rsi
    mov [rsp + 40], rdi
    mov [rsp + 48], rbp
    lea rax, [rsp + 168]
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
    ret
"#
);

#[cfg(target_arch = "aarch64")]
global_asm!(
    r#"
    .global ysa_gc_collect
    .type ysa_gc_collect,%function
ysa_gc_collect:
    sub sp, sp, #272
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
    ret

    .global ysa_gc_safepoint_poll
    .type ysa_gc_safepoint_poll,%function
ysa_gc_safepoint_poll:
    sub sp, sp, #272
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
    ret
"#
);

fn runtime_from_handle(handle: *mut c_void) -> &'static GcRuntime {
    let runtime = handle.cast::<GcRuntime>().cast_const();
    // SAFETY: native entry creates a boxed runtime handle and keeps it alive until after
    // generated code unregisters the current thread and destroys the runtime.
    unsafe { runtime.as_ref() }
        .unwrap_or_else(|| panic!("ysa GC runtime received a null allocator handle"))
}

fn executable_image(runtime: &GcRuntime) -> Option<&ExecutableImage> {
    let loaded = runtime
        .executable
        .get_or_init(|| match load_current_process_executable() {
            Ok(image) => image,
            Err(error) => panic!("failed to load current executable metadata: {error}"),
        });
    loaded.as_ref()
}

fn stack_maps(runtime: &GcRuntime) -> Option<&StackMapSection> {
    executable_image(runtime).and_then(|image| image.stack_maps.as_ref())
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

fn current_safepoint_epoch(runtime: &GcRuntime) -> usize {
    let guard = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.requested_epoch
}

fn mark_card_dirty(runtime: &GcRuntime, addr: usize) {
    let Some(card_index) = with_allocations(runtime, |allocations| {
        allocations.values().find_map(|allocation| {
            if root_points_to_allocation(addr, allocation) {
                Some((addr - allocation.base) / CARD_SIZE)
            } else {
                None
            }
        })
    }) else {
        return;
    };
    let byte_index = card_index / CARDS_PER_BYTE;
    let bit_index = card_index % CARDS_PER_BYTE;
    if let Ok(mut table) = runtime.card_table.lock() {
        table[byte_index] |= 1 << bit_index;
    }
}

fn request_background_collection(runtime: &GcRuntime) {
    if stack_maps(runtime).is_none() {
        return;
    }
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
    let handle = thread::spawn(move || background_worker_loop(worker_runtime));
    let mut worker = match runtime.background_worker.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *worker = Some(handle);
}

fn stop_background_worker(runtime: &GcRuntime) {
    runtime.background_shutdown.store(true, Ordering::Release);
    runtime.background_cv.notify_all();
    runtime.safepoint_cv.notify_all();
    let handle = {
        let mut worker = match runtime.background_worker.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        worker.take()
    };
    if let Some(handle) = handle {
        if handle.join().is_err() {
            panic!("ysa GC background worker panicked");
        }
    }
}

fn background_worker_loop(runtime: Arc<GcRuntime>) {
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

        collect_from_background(&runtime);
    }
}

fn request_safepoint(runtime: &GcRuntime) -> usize {
    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if state.collector_active {
        panic!("ysa GC runtime does not support nested collections");
    }
    state.collector_active = true;
    state.requested_epoch = state.requested_epoch.saturating_add(1);
    runtime.safepoint_cv.notify_all();
    state.requested_epoch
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
        if !record.parked {
            record.parked = true;
            record.local_epoch = epoch;
            record.context = Some(context);
            parked_self = true;
        } else {
            record.context = Some(context);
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
    with_threads_mut(runtime, |threads| {
        for record in threads.values_mut() {
            if record.local_epoch == epoch {
                record.parked = false;
                record.context = None;
            }
        }
    });
    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    state.parked_threads = 0;
    state.collector_active = false;
    runtime.safepoint_cv.notify_all();
}

fn collect_from_background(runtime: &GcRuntime) -> usize {
    let epoch = request_safepoint(runtime);
    if !await_all_threads_parked_by_background(runtime)
        || runtime.background_shutdown.load(Ordering::Acquire)
    {
        release_safepoint(runtime, epoch);
        return 0;
    }
    let reclaimed = collect_roots(runtime);
    release_safepoint(runtime, epoch);
    reclaimed
}

fn collect_roots(runtime: &GcRuntime) -> usize {
    let Some(stack_maps) = stack_maps(runtime) else {
        panic!("native GC collection requires LLVM stack maps to be present");
    };

    let mut roots = Vec::new();
    with_threads(runtime, |threads| {
        for record in threads.values() {
            if !record.parked {
                continue;
            }
            let context = record
                .context
                .unwrap_or_else(|| panic!("parked thread is missing a safepoint context"));
            roots.extend(resolve_stack_map_roots(stack_maps, &context));
        }
    });
    let mut mark_state = CollectorMarkState {
        allocations: with_allocations(runtime, Clone::clone),
        marked: HashSet::new(),
        worklist: Vec::new(),
    };
    for root in roots {
        mark_edge(&mut mark_state, root);
    }
    trace_marked_allocations(&mut mark_state);
    sweep_unreachable_allocations(runtime, &mark_state.marked)
}

fn trace_marked_allocations(mark_state: &mut CollectorMarkState) {
    while let Some(allocation_id) = mark_state.worklist.pop() {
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
        let context = mark_state as *mut CollectorMarkState as *mut c_void;
        // SAFETY: the trace callback is generated by YSA codegen for the exact allocated element
        // type. The base pointer and element count are the values recorded when this allocation
        // was created, and `context` remains valid for the duration of collection.
        unsafe {
            trace(
                allocation.base as *mut c_void,
                allocation.element_count,
                context,
            );
        }
    }
}

fn sweep_unreachable_allocations(runtime: &GcRuntime, marked: &HashSet<usize>) -> usize {
    let mut reclaimed = 0usize;
    with_allocations_mut(runtime, |allocations| {
        allocations.retain(|allocation_id, allocation| {
            if marked.contains(allocation_id) {
                true
            } else {
                reclaimed += 1;
                let layout = Layout::from_size_align(allocation.size.max(1), allocation.align)
                    .unwrap_or_else(|_| {
                        panic!(
                            "invalid allocation layout during sweep: size={} align={}",
                            allocation.size, allocation.align
                        )
                    });
                // SAFETY: every tracked allocation was created by `alloc_zeroed` with the same
                // validated layout, and we remove the record before the memory becomes reachable
                // again.
                unsafe { dealloc(allocation.base as *mut u8, layout) };
                false
            }
        });
    });
    reclaimed
}

fn mark_edge(mark_state: &mut CollectorMarkState, root: usize) {
    let Some((allocation_id, _)) = mark_state
        .allocations
        .iter()
        .find(|(_, allocation)| root_points_to_allocation(root, *allocation))
    else {
        return;
    };
    if mark_state.marked.insert(*allocation_id) {
        mark_state.worklist.push(*allocation_id);
    }
}

fn root_points_to_allocation(root: usize, allocation: &AllocationRecord) -> bool {
    root >= allocation.base && root < allocation.base.saturating_add(allocation.size.max(1))
}

fn resolve_stack_map_roots(stack_maps: &StackMapSection, context: &SafepointContext) -> Vec<usize> {
    let relative_pc = context
        .return_address
        .checked_sub(stack_maps.load_bias)
        .unwrap_or_else(|| {
            panic!(
                "return address `{:#x}` is below stack map load bias `{:#x}`",
                context.return_address, stack_maps.load_bias
            )
        });
    let record = find_stack_map_record(stack_maps, relative_pc).unwrap_or_else(|| {
        panic!(
            "no LLVM stack map record matched return address `{:#x}` (relative `{:#x}`)",
            context.return_address, relative_pc
        )
    });
    record
        .locations
        .iter()
        .filter_map(|location| resolve_stack_map_location(stack_maps, context, *location))
        .filter(|root| *root != 0)
        .collect()
}

fn find_stack_map_record(
    stack_maps: &StackMapSection,
    relative_pc: usize,
) -> Option<&StackMapRecord> {
    let mut record_index = 0usize;
    for function in &stack_maps.functions {
        let function_start = function.address as usize;
        let function_end = function_start
            .saturating_add(function.stack_size as usize)
            .max(function_start);
        let record_count = function.record_count as usize;
        let function_records = &stack_maps.records[record_index..record_index + record_count];
        record_index += record_count;
        if relative_pc < function_start {
            continue;
        }
        for record in function_records {
            let record_pc = function_start.saturating_add(record.instruction_offset as usize);
            if record_pc == relative_pc {
                return Some(record);
            }
        }
        if relative_pc < function_end {
            return None;
        }
    }
    None
}

fn resolve_stack_map_location(
    stack_maps: &StackMapSection,
    context: &SafepointContext,
    location: StackMapLocation,
) -> Option<usize> {
    match location.kind {
        StackMapLocationKind::Register => register_value(context, location.dwarf_reg_num),
        StackMapLocationKind::Direct => {
            let base = register_value(context, location.dwarf_reg_num)?;
            Some(base.wrapping_add_signed(location.offset_or_small_constant as isize))
        }
        StackMapLocationKind::Indirect => {
            let base = register_value(context, location.dwarf_reg_num)?;
            let address = base.wrapping_add_signed(location.offset_or_small_constant as isize);
            // SAFETY: LLVM stack map locations are generated for the current machine state at the
            // safepoint. Reading a machine-word from a recorded indirect location is how the exact
            // runtime materializes a spilled root value.
            Some(unsafe { *(address as *const usize) })
        }
        StackMapLocationKind::Constant => Some(location.offset_or_small_constant as usize),
        StackMapLocationKind::ConstIndex => stack_maps
            .constants
            .get(location.offset_or_small_constant as usize)
            .copied()
            .map(|value| value as usize),
    }
}

fn register_value(context: &SafepointContext, dwarf_reg_num: u16) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    {
        return match dwarf_reg_num {
            0 => Some(context.rax),
            1 => Some(context.rdx),
            2 => Some(context.rcx),
            3 => Some(context.rbx),
            4 => Some(context.rsi),
            5 => Some(context.rdi),
            6 => Some(context.rbp),
            7 => Some(context.rsp),
            8 => Some(context.r8),
            9 => Some(context.r9),
            10 => Some(context.r10),
            11 => Some(context.r11),
            12 => Some(context.r12),
            13 => Some(context.r13),
            14 => Some(context.r14),
            15 => Some(context.r15),
            16 => Some(context.return_address),
            _ => None,
        };
    }

    #[cfg(target_arch = "aarch64")]
    {
        return match dwarf_reg_num {
            0 => Some(context.x0),
            1 => Some(context.x1),
            2 => Some(context.x2),
            3 => Some(context.x3),
            4 => Some(context.x4),
            5 => Some(context.x5),
            6 => Some(context.x6),
            7 => Some(context.x7),
            8 => Some(context.x8),
            9 => Some(context.x9),
            10 => Some(context.x10),
            11 => Some(context.x11),
            12 => Some(context.x12),
            13 => Some(context.x13),
            14 => Some(context.x14),
            15 => Some(context.x15),
            16 => Some(context.x16),
            17 => Some(context.x17),
            18 => Some(context.x18),
            19 => Some(context.x19),
            20 => Some(context.x20),
            21 => Some(context.x21),
            22 => Some(context.x22),
            23 => Some(context.x23),
            24 => Some(context.x24),
            25 => Some(context.x25),
            26 => Some(context.x26),
            27 => Some(context.x27),
            28 => Some(context.x28),
            29 => Some(context.x29),
            30 => Some(context.x30),
            31 => Some(context.sp),
            32 => Some(context.return_address),
            _ => None,
        };
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    match dwarf_reg_num {
        _ => None,
    }
}

fn load_current_process_executable() -> Result<Option<ExecutableImage>, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("could not determine current executable path: {error}"))?;
    let bytes = std::fs::read(&executable)
        .map_err(|error| format!("could not read `{}`: {error}", executable.display()))?;
    let load_bias = current_process_load_bias(&bytes, &executable)?;
    let stack_maps = match find_elf_section(&bytes, ".llvm_stackmaps")? {
        Some(section) => parse_stack_map_section(section, load_bias)?,
        None => None,
    };
    Ok(Some(ExecutableImage { stack_maps }))
}

fn find_elf_section<'a>(bytes: &'a [u8], name: &str) -> Result<Option<&'a [u8]>, String> {
    if bytes.len() < 64 {
        return Err("ELF image is too small".to_string());
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err("current executable is not an ELF image".to_string());
    }
    if bytes[4] != 2 {
        return Err(format!("unsupported ELF class `{}`", bytes[4]));
    }
    if bytes[5] != 1 {
        return Err(format!("unsupported ELF endianness `{}`", bytes[5]));
    }

    let section_header_offset = read_u64(bytes, 40)? as usize;
    let section_header_entry_size = read_u16(bytes, 58)? as usize;
    let section_header_count = read_u16(bytes, 60)? as usize;
    let section_name_table_index = read_u16(bytes, 62)? as usize;

    if section_header_entry_size < 64 {
        return Err(format!(
            "unsupported ELF section header entry size `{section_header_entry_size}`"
        ));
    }
    if section_header_count == 0 {
        return Ok(None);
    }
    let section_headers_end = section_header_offset
        .checked_add(section_header_entry_size.saturating_mul(section_header_count))
        .ok_or_else(|| "ELF section header table overflowed".to_string())?;
    if section_headers_end > bytes.len() {
        return Err("ELF section header table extends past file end".to_string());
    }
    if section_name_table_index >= section_header_count {
        return Err(format!(
            "ELF section name table index `{section_name_table_index}` is out of range"
        ));
    }

    let string_header_offset =
        section_header_offset + section_name_table_index * section_header_entry_size;
    let string_table_offset = read_u64(bytes, string_header_offset + 24)? as usize;
    let string_table_size = read_u64(bytes, string_header_offset + 32)? as usize;
    let string_table = slice_at(bytes, string_table_offset, string_table_size)?;

    for index in 0..section_header_count {
        let header_offset = section_header_offset + index * section_header_entry_size;
        let name_offset = read_u32(bytes, header_offset)? as usize;
        let section_name = read_c_string(string_table, name_offset)
            .ok_or_else(|| format!("ELF section name offset `{name_offset}` is invalid"))?;
        if section_name != name {
            continue;
        }
        let offset = read_u64(bytes, header_offset + 24)? as usize;
        let size = read_u64(bytes, header_offset + 32)? as usize;
        return slice_at(bytes, offset, size).map(Some);
    }
    Ok(None)
}

fn current_process_load_bias(bytes: &[u8], executable: &std::path::Path) -> Result<usize, String> {
    let mapping_start = load_mapping_start(executable)?;
    let base_virtual_address = elf_base_virtual_address(bytes)?;
    mapping_start
        .checked_sub(base_virtual_address)
        .ok_or_else(|| {
            format!(
                "process mapping start `{mapping_start:#x}` is below ELF base virtual address `{base_virtual_address:#x}`"
            )
        })
}

fn load_mapping_start(executable: &std::path::Path) -> Result<usize, String> {
    let executable = executable
        .canonicalize()
        .map_err(|error| format!("could not canonicalize `{}`: {error}", executable.display()))?;
    let maps = std::fs::read_to_string("/proc/self/maps")
        .map_err(|error| format!("could not read `/proc/self/maps`: {error}"))?;
    for line in maps.lines() {
        let mut parts = line.split_whitespace();
        let Some(range) = parts.next() else { continue };
        let Some(perms) = parts.next() else { continue };
        let Some(offset) = parts.next() else { continue };
        let _dev = parts.next();
        let _inode = parts.next();
        let Some(path) = parts.next() else { continue };
        if path != executable.to_string_lossy() {
            continue;
        }
        if offset != "00000000" || !perms.contains('r') {
            continue;
        }
        let Some((start, _end)) = range.split_once('-') else {
            return Err(format!("invalid mapping range `{range}`"));
        };
        return usize::from_str_radix(start, 16)
            .map_err(|error| format!("invalid mapping start `{start}`: {error}"));
    }
    Err(format!(
        "could not find a `/proc/self/maps` entry for `{}` with file offset 0",
        executable.display()
    ))
}

fn elf_base_virtual_address(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() < 64 {
        return Err("ELF image is too small".to_string());
    }
    let program_header_offset = read_u64(bytes, 32)? as usize;
    let program_header_entry_size = read_u16(bytes, 54)? as usize;
    let program_header_count = read_u16(bytes, 56)? as usize;
    if program_header_entry_size < 56 {
        return Err(format!(
            "unsupported ELF program header entry size `{program_header_entry_size}`"
        ));
    }
    let mut base = None;
    for index in 0..program_header_count {
        let header_offset = program_header_offset + index * program_header_entry_size;
        if read_u32(bytes, header_offset)? != 1 {
            continue;
        }
        if read_u64(bytes, header_offset + 8)? != 0 {
            continue;
        }
        let vaddr = read_u64(bytes, header_offset + 16)? as usize;
        base = Some(vaddr);
        break;
    }
    base.ok_or_else(|| "could not find ELF PT_LOAD segment with file offset 0".to_string())
}

fn parse_stack_map_section(
    bytes: &[u8],
    load_bias: usize,
) -> Result<Option<StackMapSection>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() < 16 {
        return Err("LLVM stack map section is too small".to_string());
    }

    let version = bytes[0];
    if version != 3 {
        return Err(format!("unsupported LLVM stack map version `{version}`"));
    }
    if bytes[1] != 0 || read_u16(bytes, 2)? != 0 {
        return Err("LLVM stack map header reserved fields must be zero".to_string());
    }

    let mut cursor = 4usize;
    let function_count = read_u32(bytes, cursor)? as usize;
    cursor += 4;
    let constant_count = read_u32(bytes, cursor)? as usize;
    cursor += 4;
    let record_count = read_u32(bytes, cursor)? as usize;
    cursor += 4;

    let mut functions = Vec::with_capacity(function_count);
    for _ in 0..function_count {
        let address = read_u64(bytes, cursor)?;
        let stack_size = read_u64(bytes, cursor + 8)?;
        let record_count = read_u64(bytes, cursor + 16)?;
        functions.push(StackMapFunction {
            address,
            stack_size,
            record_count,
        });
        cursor += 24;
    }

    let mut constants = Vec::with_capacity(constant_count);
    for _ in 0..constant_count {
        constants.push(read_u64(bytes, cursor)?);
        cursor += 8;
    }

    let mut records = Vec::with_capacity(record_count);
    for _ in 0..record_count {
        let _patch_point_id = read_u64(bytes, cursor)?;
        let instruction_offset = read_u32(bytes, cursor + 8)?;
        let _record_flags = read_u16(bytes, cursor + 12)?;
        let location_count = read_u16(bytes, cursor + 14)? as usize;
        cursor += 16;

        let mut locations = Vec::with_capacity(location_count);
        for _ in 0..location_count {
            let kind = parse_stack_map_location_kind(bytes[cursor])?;
            if bytes[cursor + 1] != 0 {
                return Err("LLVM stack map location reserved byte must be zero".to_string());
            }
            let _size = read_u16(bytes, cursor + 2)?;
            let dwarf_reg_num = read_u16(bytes, cursor + 4)?;
            if read_u16(bytes, cursor + 6)? != 0 {
                return Err("LLVM stack map location reserved field must be zero".to_string());
            }
            let offset_or_small_constant = read_i32(bytes, cursor + 8)?;
            locations.push(StackMapLocation {
                kind,
                dwarf_reg_num,
                offset_or_small_constant,
            });
            cursor += 12;
        }

        cursor = align_up(cursor, 8)?;
        let _padding = read_u16(bytes, cursor)?;
        let live_out_count = read_u16(bytes, cursor + 2)? as usize;
        cursor += 4;

        for _ in 0..live_out_count {
            let _dwarf_reg_num = read_u16(bytes, cursor)?;
            if bytes[cursor + 2] != 0 {
                return Err("LLVM stack map live-out reserved byte must be zero".to_string());
            }
            let _size_in_bytes = bytes[cursor + 3];
            cursor += 4;
        }

        cursor = align_up(cursor, 8)?;
        records.push(StackMapRecord {
            instruction_offset,
            locations,
        });
    }

    if cursor != bytes.len() {
        return Err(format!(
            "LLVM stack map parser ended at byte `{cursor}` but section length is `{}`",
            bytes.len()
        ));
    }

    Ok(Some(StackMapSection {
        load_bias,
        functions,
        constants,
        records,
    }))
}

fn parse_stack_map_location_kind(byte: u8) -> Result<StackMapLocationKind, String> {
    match byte {
        0x1 => Ok(StackMapLocationKind::Register),
        0x2 => Ok(StackMapLocationKind::Direct),
        0x3 => Ok(StackMapLocationKind::Indirect),
        0x4 => Ok(StackMapLocationKind::Constant),
        0x5 => Ok(StackMapLocationKind::ConstIndex),
        other => Err(format!(
            "unsupported LLVM stack map location kind `{other}`"
        )),
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = slice_at(bytes, offset, 2)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = slice_at(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, String> {
    let slice = slice_at(bytes, offset, 4)?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let slice = slice_at(bytes, offset, 8)?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn slice_at(bytes: &[u8], offset: usize, size: usize) -> Result<&[u8], String> {
    let end = offset
        .checked_add(size)
        .ok_or_else(|| format!("byte range `{offset}..` overflowed"))?;
    bytes
        .get(offset..end)
        .ok_or_else(|| format!("byte range `{offset}..{end}` is out of bounds"))
}

fn read_c_string(bytes: &[u8], offset: usize) -> Option<&str> {
    let tail = bytes.get(offset..)?;
    let end = tail.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&tail[..end]).ok()
}

fn align_up(value: usize, alignment: usize) -> Result<usize, String> {
    let remainder = value % alignment;
    if remainder == 0 {
        return Ok(value);
    }
    value
        .checked_add(alignment - remainder)
        .ok_or_else(|| format!("alignment overflowed for value `{value}`"))
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_runtime_create() -> *mut c_void {
    let runtime = Arc::new(GcRuntime::default());
    let _ = stack_maps(runtime.as_ref());
    start_background_worker(&runtime);
    Arc::into_raw(runtime).cast_mut().cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_runtime_destroy(runtime: *mut c_void) {
    if runtime.is_null() {
        return;
    }
    let runtime = runtime.cast::<GcRuntime>();
    // SAFETY: the handle was produced by `Arc::into_raw` in `ysa_gc_runtime_create` and is
    // destroyed only after generated code unregisters the current thread and stops using it.
    let runtime = unsafe { Arc::from_raw(runtime) };
    stop_background_worker(&runtime);
}

#[unsafe(no_mangle)]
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
        runtime: runtime as *const GcRuntime as *mut c_void,
        thread_id,
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_unregister_current_thread(runtime: *mut c_void) {
    let runtime = runtime_from_handle(runtime);
    let Some(thread) = current_thread() else {
        return;
    };
    if !std::ptr::eq(
        thread.runtime.cast_const(),
        runtime as *const GcRuntime as *const c_void,
    ) {
        panic!("ysa GC runtime thread unregister used the wrong allocator handle");
    }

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
pub extern "C" fn ysa_gc_alloc_raw(
    runtime: *mut c_void,
    size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    let runtime = runtime_from_handle(runtime);
    let align = align.max(1).next_power_of_two();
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
    });
    raw.cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_realloc_raw(
    runtime: *mut c_void,
    old_ptr: *mut c_void,
    old_size: usize,
    new_size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    let new_ptr = ysa_gc_alloc_raw(runtime, new_size, align, trace, element_count);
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
pub extern "C" fn ysa_gc_mark_edge(context: *mut c_void, ptr: *mut c_void) {
    if context.is_null() || ptr.is_null() {
        return;
    }
    let mark_state = context.cast::<CollectorMarkState>();
    // SAFETY: `context` is created by `collect_roots` from a live `CollectorMarkState` and is
    // only used during that collection cycle by YSA-generated trace callbacks.
    let mark_state = unsafe { mark_state.as_mut() }
        .unwrap_or_else(|| panic!("ysa GC mark edge received an invalid collector context"));
    mark_edge(mark_state, ptr as usize);
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_write_barrier(ptr: *mut c_void, _value: *mut c_void) {
    let Some(thread) = current_thread() else {
        return;
    };
    let runtime = runtime_from_handle(thread.runtime);
    mark_card_dirty(runtime, ptr as usize);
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
extern "C" fn ysa_gc_collect_impl(context: *const SafepointContext) -> usize {
    let runtime = current_thread_runtime();
    let Some(thread_id) = current_thread_id() else {
        panic!("ysa GC runtime collect requires the current thread to be registered");
    };
    let context = unsafe { context.as_ref() }
        .copied()
        .unwrap_or_else(|| panic!("ysa GC runtime collect received a null safepoint context"));

    let epoch = request_safepoint(runtime);
    await_all_threads_parked(runtime, epoch, thread_id, context);

    let reclaimed = collect_roots(runtime);

    release_safepoint(runtime, epoch);
    reclaimed
}

#[unsafe(no_mangle)]
extern "C" fn ysa_gc_safepoint_poll_impl(context: *const SafepointContext) {
    let runtime = current_thread_runtime();
    let Some(thread_id) = current_thread_id() else {
        panic!("ysa GC safepoint poll reached on an unregistered thread");
    };
    let context = unsafe { context.as_ref() }
        .copied()
        .unwrap_or_else(|| panic!("ysa GC poll received a null safepoint context"));

    let requested_epoch = current_safepoint_epoch(runtime);
    let mut should_park = false;
    with_threads_mut(runtime, |threads| {
        let Some(record) = threads.get_mut(&thread_id) else {
            panic!("ysa GC runtime poll observed a missing registered thread");
        };
        record.context = Some(context);
        if record.local_epoch < requested_epoch {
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

    let mut state = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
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
pub extern "C" fn ysa_gc_allocation_count(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), HashMap::len)
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_total_allocation_bytes(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), |allocations| {
        allocations.values().map(|allocation| allocation.size).sum()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_registered_alignment_sum(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), |allocations| {
        allocations
            .values()
            .map(|allocation| allocation.align)
            .sum()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_registered_pointer_xor(runtime: *mut c_void) -> usize {
    with_allocations(runtime_from_handle(runtime), |allocations| {
        allocations
            .values()
            .fold(0usize, |acc, allocation| acc ^ allocation.base)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_stackmap_record_count(runtime: *mut c_void) -> usize {
    stack_maps(runtime_from_handle(runtime)).map_or(0, |section| section.records.len())
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_stackmap_function_count(runtime: *mut c_void) -> usize {
    stack_maps(runtime_from_handle(runtime)).map_or(0, |section| section.functions.len())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::sync::{
        Arc, Barrier, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    };
    use std::thread;

    use super::{
        SafepointContext, StackMapLocationKind, align_up, await_all_threads_parked,
        current_safepoint_epoch, parse_stack_map_section, registered_thread_count,
        release_safepoint, request_safepoint, ysa_gc_alloc_raw, ysa_gc_allocation_count,
        ysa_gc_mark_edge, ysa_gc_register_current_thread, ysa_gc_registered_alignment_sum,
        ysa_gc_runtime_create, ysa_gc_runtime_destroy, ysa_gc_safepoint_poll_impl,
        ysa_gc_stackmap_function_count, ysa_gc_stackmap_record_count,
        ysa_gc_total_allocation_bytes, ysa_gc_unregister_current_thread,
    };

    fn test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn create_runtime() -> *mut c_void {
        ysa_gc_runtime_create()
    }

    fn destroy_runtime(runtime: *mut c_void) {
        ysa_gc_runtime_destroy(runtime);
    }

    #[test]
    fn allocates_and_tracks_metadata() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();
        let before = ysa_gc_allocation_count(runtime);
        let bytes_before = ysa_gc_total_allocation_bytes(runtime);
        let align_before = ysa_gc_registered_alignment_sum(runtime);

        let ptr = ysa_gc_alloc_raw(runtime, 16, 8, None, 1);
        assert!(!ptr.is_null());
        assert_eq!(ysa_gc_allocation_count(runtime), before + 1);
        assert_eq!(ysa_gc_total_allocation_bytes(runtime), bytes_before + 16);
        assert_eq!(ysa_gc_registered_alignment_sum(runtime), align_before + 8);
        destroy_runtime(runtime);
    }

    #[test]
    fn alloc_is_thread_safe() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();
        let before = ysa_gc_allocation_count(runtime);
        let runtime_addr = runtime as usize;
        let threads = (0..4)
            .map(|_| {
                thread::spawn(move || {
                    let ptr = ysa_gc_alloc_raw(runtime_addr as *mut c_void, 8, 8, None, 1);
                    assert!(!ptr.is_null());
                })
            })
            .collect::<Vec<_>>();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(ysa_gc_allocation_count(runtime), before + 4);
        destroy_runtime(runtime);
    }

    #[test]
    fn registers_and_unregisters_threads() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();
        let runtime_ref = super::runtime_from_handle(runtime);
        let before = registered_thread_count(runtime_ref);

        ysa_gc_register_current_thread(runtime);
        assert_eq!(registered_thread_count(runtime_ref), before + 1);
        ysa_gc_register_current_thread(runtime);
        assert_eq!(registered_thread_count(runtime_ref), before + 1);
        ysa_gc_unregister_current_thread(runtime);
        assert_eq!(registered_thread_count(runtime_ref), before);
        destroy_runtime(runtime);
    }

    #[test]
    fn collect_requests_and_releases_a_safepoint() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();
        let runtime_ref = super::runtime_from_handle(runtime);
        ysa_gc_register_current_thread(runtime);
        let before_epoch = current_safepoint_epoch(runtime_ref);
        let epoch = request_safepoint(runtime_ref);
        await_all_threads_parked(
            runtime_ref,
            epoch,
            super::current_thread_id().unwrap(),
            SafepointContext::default(),
        );
        release_safepoint(runtime_ref, epoch);
        assert_eq!(current_safepoint_epoch(runtime_ref), before_epoch + 1);

        ysa_gc_unregister_current_thread(runtime);
        destroy_runtime(runtime);
    }

    #[test]
    fn poll_parks_a_registered_thread_during_collection() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();
        let runtime_ref = super::runtime_from_handle(runtime);
        ysa_gc_register_current_thread(runtime);

        let worker_registered = Arc::new(Barrier::new(2));
        let poll_requested = Arc::new(AtomicBool::new(false));
        let worker_registered_worker = Arc::clone(&worker_registered);
        let poll_requested_worker = Arc::clone(&poll_requested);
        let runtime_addr = runtime as usize;
        let handle = thread::spawn(move || {
            ysa_gc_register_current_thread(runtime_addr as *mut c_void);
            worker_registered_worker.wait();
            while !poll_requested_worker.load(Ordering::SeqCst) {
                thread::yield_now();
            }
            ysa_gc_safepoint_poll_impl(&SafepointContext::default());
            ysa_gc_unregister_current_thread(runtime_addr as *mut c_void);
        });

        worker_registered.wait();
        let epoch = request_safepoint(runtime_ref);
        poll_requested.store(true, Ordering::SeqCst);
        await_all_threads_parked(
            runtime_ref,
            epoch,
            super::current_thread_id().unwrap(),
            SafepointContext::default(),
        );
        release_safepoint(runtime_ref, epoch);
        handle.join().unwrap();
        ysa_gc_unregister_current_thread(runtime);
        destroy_runtime(runtime);
    }

    #[test]
    fn parses_stack_map_section_records() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[3, 0, 0, 0]);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0x1000u64.to_le_bytes());
        bytes.extend_from_slice(&0x80u64.to_le_bytes());
        bytes.extend_from_slice(&1u64.to_le_bytes());
        bytes.extend_from_slice(&42u64.to_le_bytes());
        bytes.extend_from_slice(&99u64.to_le_bytes());
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.push(0x3);
        bytes.push(0);
        bytes.extend_from_slice(&8u16.to_le_bytes());
        bytes.extend_from_slice(&7u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&(-16i32).to_le_bytes());
        bytes.push(0x5);
        bytes.push(0);
        bytes.extend_from_slice(&8u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.resize(align_up(bytes.len(), 8).unwrap(), 0);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&9u16.to_le_bytes());
        bytes.push(0);
        bytes.push(8);
        bytes.resize(align_up(bytes.len(), 8).unwrap(), 0);

        let section = parse_stack_map_section(&bytes, 0).unwrap().unwrap();
        assert_eq!(section.functions.len(), 1);
        assert_eq!(section.constants, vec![42]);
        assert_eq!(section.functions[0].address, 0x1000);
        assert_eq!(section.functions[0].stack_size, 0x80);
        assert_eq!(section.functions[0].record_count, 1);
        assert_eq!(section.records.len(), 1);
        assert_eq!(section.records[0].instruction_offset, 16);
        assert_eq!(section.records[0].locations.len(), 2);
        assert_eq!(
            section.records[0].locations[0].kind,
            StackMapLocationKind::Indirect
        );
        assert_eq!(section.records[0].locations[0].dwarf_reg_num, 7);
        assert_eq!(
            section.records[0].locations[0].offset_or_small_constant,
            -16
        );
        assert_eq!(
            section.records[0].locations[1].kind,
            StackMapLocationKind::ConstIndex
        );
    }

    #[test]
    fn runtime_exposes_loaded_stack_map_counts() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();
        let _ = ysa_gc_stackmap_function_count(runtime);
        let _ = ysa_gc_stackmap_record_count(runtime);
        destroy_runtime(runtime);
    }

    unsafe extern "C" fn trace_single_edge(base: *mut c_void, count: usize, context: *mut c_void) {
        assert_eq!(count, 1);
        let field = base.cast::<*mut c_void>();
        // SAFETY: the test allocates the parent block with pointer-sized alignment and stores a
        // single child pointer in the first word before invoking the tracer.
        let child = unsafe { *field };
        ysa_gc_mark_edge(context, child);
    }

    #[test]
    fn trace_callbacks_keep_nested_allocations_alive() {
        let _guard = match test_lock().lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let runtime = create_runtime();

        let child = ysa_gc_alloc_raw(runtime, 8, 8, None, 1);
        assert!(!child.is_null());
        let parent = ysa_gc_alloc_raw(
            runtime,
            std::mem::size_of::<*mut c_void>(),
            std::mem::align_of::<*mut c_void>(),
            Some(trace_single_edge),
            1,
        );
        assert!(!parent.is_null());
        // SAFETY: the parent block is pointer-sized and pointer-aligned.
        unsafe {
            *(parent.cast::<*mut c_void>()) = child;
        }

        let mut mark_state = super::CollectorMarkState {
            allocations: super::with_allocations(super::runtime_from_handle(runtime), Clone::clone),
            marked: HashSet::new(),
            worklist: Vec::new(),
        };
        super::mark_edge(&mut mark_state, parent as usize);
        super::trace_marked_allocations(&mut mark_state);

        assert_eq!(mark_state.marked.len(), 2);
        destroy_runtime(runtime);
    }
}
