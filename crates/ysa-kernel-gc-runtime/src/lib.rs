#![no_std]

//! Linux kernel-direct exact garbage collector for generated YSA programs.

use core::{
    arch::{asm, global_asm},
    ffi::c_void,
    mem::{align_of, size_of},
    ptr::{self, NonNull},
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};

const PAGE_SIZE: usize = 4096;
const PROT_READ_WRITE: usize = 3;
const MAP_PRIVATE_ANONYMOUS: usize = 0x22;
const RUNTIME_MAGIC: usize = 0x5953_4147_4352_554e;
const EXIT_RUNTIME_FAILURE: usize = 127;
const THREAD_RUNNING: u32 = 0;
const THREAD_PARKED: u32 = 1;
const THREAD_EXITED: u32 = 2;
const THREAD_FINISHED: u32 = 3;
const COLLECTOR_EXCLUSION: u32 = 1 << 31;
const UNSAFE_FFI_COUNT_MASK: u32 = COLLECTOR_EXCLUSION - 1;
const FUTEX_WAIT: usize = 0;
// Handles can outlive a collector value, so identities must not restart with a new runtime.
static NEXT_PUBLIC_HANDLE: AtomicU64 = AtomicU64::new(1);
const FUTEX_WAKE: usize = 1;
const THREAD_STACK_BYTES: usize = 262_144;
const THREAD_CONTROL_BYTES: usize = 65_536;
const THREAD_GUARD_BYTES: usize = 65_536;
const THREAD_MAPPING_BYTES: usize = THREAD_STACK_BYTES + THREAD_CONTROL_BYTES + THREAD_GUARD_BYTES;
const THREAD_FLAGS: usize = 0x0000_0100
    | 0x0000_0200
    | 0x0000_0400
    | 0x0000_0800
    | 0x0001_0000
    | 0x0004_0000
    | 0x0008_0000
    | 0x0100_0000
    | 0x0020_0000;

type TraceFn = unsafe extern "C" fn(*mut c_void, usize, *mut c_void);

#[repr(C)]
struct Runtime {
    magic: usize,
    allocations: *mut Allocation,
    allocation_lock: AtomicU32,
    thread_lock: AtomicU32,
    collecting: AtomicU32,
    unsafe_ffi: AtomicU32,
    threads: *mut ThreadRecord,
    worker_lock: AtomicU32,
    workers: *mut ThreadControl,
}

#[repr(C)]
struct Allocation {
    next: *mut Allocation,
    mapping_len: usize,
    payload: *mut u8,
    size: usize,
    trace: Option<TraceFn>,
    element_count: usize,
    marked: u8,
    scanned: u8,
}

#[repr(C)]
struct ThreadLocal {
    runtime: *mut Runtime,
    previous_thread_pointer: usize,
    record: ThreadRecord,
}

#[repr(C)]
struct ThreadRecord {
    next: *mut ThreadRecord,
    state: AtomicU32,
    context_valid: AtomicU32,
    context: core::cell::UnsafeCell<SafepointContext>,
    roots: core::cell::UnsafeCell<RootSnapshot>,
}

#[repr(C)]
struct RootSnapshot {
    values: *mut usize,
    len: usize,
    mapping_len: usize,
}

#[repr(C)]
struct ThreadControl {
    join_word: AtomicU32,
    registered: AtomicU32,
    id: u64,
    next: *mut ThreadControl,
    runtime: *mut Runtime,
    start: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
    argument: *mut c_void,
    tls: ThreadLocal,
}

#[cfg(target_arch = "x86_64")]
#[repr(C)]
#[derive(Clone, Copy)]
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
#[derive(Clone, Copy)]
struct SafepointContext {
    registers: [usize; 31],
    sp: usize,
    return_address: usize,
}

#[repr(C)]
struct MarkContext {
    runtime: *mut Runtime,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum LocationKind {
    Register = 1,
    Direct = 2,
    Indirect = 3,
    Constant = 4,
    ConstIndex = 5,
}

#[derive(Clone, Copy)]
struct Location {
    kind: LocationKind,
    size: u16,
    register: u16,
    value: i32,
}

struct StackMaps {
    bytes: &'static [u8],
}

struct StackMapSection {
    function_count: usize,
    constant_count: usize,
    record_count: usize,
    functions_offset: usize,
    constants_offset: usize,
    records_offset: usize,
    end: usize,
}

struct RecordMatch {
    record_offset: usize,
    stack_size: usize,
    constant_count: usize,
    constants_offset: usize,
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    fail()
}

unsafe extern "C" {
    static __ysa_stackmaps_start: u8;
    static __ysa_stackmaps_end: u8;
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
    ret

    .global ysa_kernel_gc_clone
    .type ysa_kernel_gc_clone,@function
ysa_kernel_gc_clone:
    mov r10, rdx
    mov r8, rcx
    xor edx, edx
    mov eax, 56
    syscall
    test eax, eax
    jne 8f
    xor ebp, ebp
    pop rdi
    call ysa_kernel_gc_thread_entry
    xor edi, edi
    mov eax, 60
    syscall
8:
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
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    str x30, [sp, #240]
    add x9, sp, #272
    str x9, [sp, #248]
    str x30, [sp, #256]
    mov x0, sp
    bl ysa_gc_collect_impl
    ldp x19, x20, [sp, #152]
    ldp x21, x22, [sp, #168]
    ldp x23, x24, [sp, #184]
    ldp x25, x26, [sp, #200]
    ldp x27, x28, [sp, #216]
    ldp x29, x30, [sp, #232]
    add sp, sp, #272
    ret

    .global ysa_gc_safepoint_poll
    .type ysa_gc_safepoint_poll,%function
ysa_gc_safepoint_poll:
    sub sp, sp, #272
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    str x30, [sp, #240]
    add x9, sp, #272
    str x9, [sp, #248]
    str x30, [sp, #256]
    mov x0, sp
    bl ysa_gc_safepoint_poll_impl
    ldp x19, x20, [sp, #152]
    ldp x21, x22, [sp, #168]
    ldp x23, x24, [sp, #184]
    ldp x25, x26, [sp, #200]
    ldp x27, x28, [sp, #216]
    ldp x29, x30, [sp, #232]
    add sp, sp, #272
    ret

    .global ysa_kernel_gc_clone
    .type ysa_kernel_gc_clone,%function
ysa_kernel_gc_clone:
    mov x4, x2
    mov x3, x3
    mov x2, xzr
    mov x8, #220
    svc #0
    cbnz x0, 8f
    mov x29, xzr
    ldr x0, [sp]
    add sp, sp, #16
    bl ysa_kernel_gc_thread_entry
    mov x0, xzr
    mov x8, #93
    svc #0
8:
    ret
"#
);

unsafe extern "C" {
    fn ysa_kernel_gc_clone(
        flags: usize,
        child_stack: *mut u8,
        child_tid: *mut AtomicU32,
        tls: *mut ThreadLocal,
    ) -> isize;
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_runtime_create() -> *mut c_void {
    let Some(mapping) = map_zeroed(PAGE_SIZE) else {
        return ptr::null_mut();
    };
    let runtime = mapping.cast::<Runtime>();
    // SAFETY: mmap returned one writable page aligned for Runtime.
    unsafe {
        runtime.write(Runtime {
            magic: RUNTIME_MAGIC,
            allocations: ptr::null_mut(),
            allocation_lock: AtomicU32::new(0),
            thread_lock: AtomicU32::new(0),
            collecting: AtomicU32::new(0),
            unsafe_ffi: AtomicU32::new(0),
            threads: ptr::null_mut(),
            worker_lock: AtomicU32::new(0),
            workers: ptr::null_mut(),
        });
    }
    runtime.cast().as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_runtime_destroy(runtime: *mut c_void) {
    let Some(runtime) = valid_runtime(runtime) else {
        return;
    };
    // SAFETY: the entry wrapper destroys the runtime after unregistering its only active thread.
    unsafe {
        if !(*runtime.as_ptr()).threads.is_null() {
            fail_with(b"ysa kernel GC runtime destroyed with registered threads\n");
        }
        if !(*runtime.as_ptr()).workers.is_null() {
            fail_with(b"ysa kernel GC runtime destroyed with unjoined workers\n");
        }
        let mut allocation = (*runtime.as_ptr()).allocations;
        while let Some(current) = NonNull::new(allocation) {
            let next = (*current.as_ptr()).next;
            unmap(current.cast().as_ptr(), (*current.as_ptr()).mapping_len);
            allocation = next;
        }
        (*runtime.as_ptr()).magic = 0;
        unmap(runtime.cast().as_ptr(), PAGE_SIZE);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_register_current_thread(runtime: *mut c_void) {
    let Some(runtime) = valid_runtime(runtime) else {
        fail();
    };
    let Some(mapping) = map_zeroed(PAGE_SIZE) else {
        fail();
    };
    let tls = mapping.cast::<ThreadLocal>();
    let previous = thread_pointer();
    // SAFETY: mmap returned writable storage and runtime was validated above.
    unsafe {
        tls.write(ThreadLocal {
            runtime: runtime.as_ptr(),
            previous_thread_pointer: previous,
            record: ThreadRecord {
                next: ptr::null_mut(),
                state: AtomicU32::new(THREAD_RUNNING),
                context_valid: AtomicU32::new(0),
                context: core::cell::UnsafeCell::new(zero_context()),
                roots: core::cell::UnsafeCell::new(empty_root_snapshot()),
            },
        });
        add_thread(runtime.as_ptr(), ptr::addr_of_mut!((*tls.as_ptr()).record));
        set_thread_pointer(tls.addr().get());
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_unregister_current_thread(runtime: *mut c_void) {
    let tls = current_tls();
    if tls.is_null() {
        return;
    }
    // SAFETY: current_tls returns the block installed by registration.
    unsafe {
        if (*tls).runtime.cast::<c_void>() != runtime {
            fail();
        }
        remove_thread((*tls).runtime, ptr::addr_of_mut!((*tls).record));
        release_root_snapshot(ptr::addr_of_mut!((*tls).record));
        let previous = (*tls).previous_thread_pointer;
        set_thread_pointer(previous);
        unmap(tls.cast(), PAGE_SIZE);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_current_thread_is_registered() -> u8 {
    u8::from(!current_tls().is_null())
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_alloc_raw(
    runtime: *mut c_void,
    size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    let Some(runtime) = valid_runtime(runtime) else {
        return ptr::null_mut();
    };
    let Some(align) = normalize_alignment(align) else {
        return ptr::null_mut();
    };
    let payload_size = size.max(1);
    let Some(required) = size_of::<Allocation>()
        .checked_add(align - 1)
        .and_then(|value| value.checked_add(payload_size))
    else {
        return ptr::null_mut();
    };
    let Some(mapping_len) = align_up(required, PAGE_SIZE) else {
        return ptr::null_mut();
    };
    let Some(mapping) = map_zeroed(mapping_len) else {
        return ptr::null_mut();
    };
    let header = mapping.cast::<Allocation>();
    let payload_start = mapping.addr().get() + size_of::<Allocation>();
    let Some(payload_address) = align_up(payload_start, align) else {
        // SAFETY: mapping and length came from mmap above.
        unsafe { unmap(mapping.as_ptr(), mapping_len) };
        return ptr::null_mut();
    };
    let payload = payload_address as *mut u8;
    lock(unsafe { &runtime.as_ref().allocation_lock });
    // SAFETY: the mapping covers the header and aligned payload, and allocation_lock protects the
    // intrusive list from concurrent allocation and collection.
    unsafe {
        header.write(Allocation {
            next: (*runtime.as_ptr()).allocations,
            mapping_len,
            payload,
            size: payload_size,
            trace,
            element_count,
            marked: 0,
            scanned: 0,
        });
        (*runtime.as_ptr()).allocations = header.as_ptr();
    }
    unlock(unsafe { &runtime.as_ref().allocation_lock });
    payload.cast()
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_realloc_raw(
    runtime: *mut c_void,
    old: *mut c_void,
    old_size: usize,
    new_size: usize,
    align: usize,
    trace: Option<TraceFn>,
    element_count: usize,
) -> *mut c_void {
    let new = ysa_gc_alloc_raw(runtime, new_size, align, trace, element_count);
    if new.is_null() || old.is_null() {
        return new;
    }
    // SAFETY: the compiler supplies the old allocation and its layout. The new allocation above
    // has at least new_size writable bytes and the ranges cannot overlap because each uses mmap.
    unsafe { ptr::copy_nonoverlapping(old.cast::<u8>(), new.cast::<u8>(), old_size.min(new_size)) };
    new
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_mark_edge(context: *mut c_void, value: *mut c_void) {
    if context.is_null() || value.is_null() {
        return;
    }
    // SAFETY: trace callbacks receive the MarkContext created by collect.
    let mark = unsafe { &mut *context.cast::<MarkContext>() };
    mark_address(mark.runtime, value.addr());
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_write_barrier(_slot: *mut c_void, _value: *mut c_void) {}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_exit_managed() {
    let tls = current_tls();
    if tls.is_null() {
        fail_with(b"ysa kernel GC native exit on an unregistered thread\n");
    }
    // SAFETY: registered threads own their TLS record.
    unsafe {
        if (*tls).record.context_valid.load(Ordering::Acquire) == 0 {
            fail_with(b"ysa kernel GC native exit without a root snapshot\n");
        }
        (*tls).record.state.store(THREAD_EXITED, Ordering::Release);
        futex_wake(ptr::addr_of!((*tls).record.state), usize::MAX);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_enter_managed() {
    let tls = current_tls();
    if tls.is_null() {
        fail_with(b"ysa kernel GC managed entry on an unregistered thread\n");
    }
    // SAFETY: registered threads own their TLS record and runtime remains live.
    unsafe {
        enter_managed(tls);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_begin_unsafe_ffi() {
    let tls = current_tls();
    if tls.is_null() {
        fail_with(b"ysa kernel GC unsafe FFI entry on an unregistered thread\n");
    }
    // SAFETY: registered threads keep their runtime alive.
    unsafe { begin_unsafe_ffi((*tls).runtime) };
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_end_unsafe_ffi() {
    let tls = current_tls();
    if tls.is_null() {
        fail_with(b"ysa kernel GC unsafe FFI exit on an unregistered thread\n");
    }
    // SAFETY: registered threads keep their runtime alive.
    unsafe { end_unsafe_ffi((*tls).runtime) };
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_spawn_thread(
    runtime: *mut c_void,
    start: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void>,
    arg: *mut c_void,
    out: *mut u64,
) -> i32 {
    let (Some(runtime), Some(start)) = (valid_runtime(runtime), start) else {
        return 22;
    };
    if out.is_null() {
        return 22;
    }
    spawn_thread(runtime.as_ptr(), start, arg, out)
}

#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_join_thread(runtime: *mut c_void, handle: u64) -> i32 {
    let Some(runtime) = valid_runtime(runtime) else {
        return 22;
    };
    let control = match take_worker(runtime.as_ptr(), handle) {
        WorkerClaim::Claimed(control) => control,
        WorkerClaim::Missing => return 22,
        WorkerClaim::Current => return 35,
    };
    // SAFETY: take_worker claims a live runtime-owned control mapping exactly once.
    unsafe {
        while (*control.as_ptr()).join_word.load(Ordering::Acquire) != 0 {
            let current = (*control.as_ptr()).join_word.load(Ordering::Relaxed);
            if current != 0 {
                futex_wait(ptr::addr_of!((*control.as_ptr()).join_word), current);
            }
        }
        unmap(control.cast().as_ptr(), THREAD_MAPPING_BYTES);
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn ysa_gc_safepoint_poll_impl(context: *const SafepointContext) {
    if context.is_null() {
        fail();
    }
    let tls = current_tls();
    if tls.is_null() {
        // Raw native workers cannot own managed roots and do not participate in collection.
        return;
    }
    // SAFETY: the assembly shim owns context for this call and the current thread owns tls.
    unsafe {
        (*(*tls).record.context.get()).clone_from(&*context);
        snapshot_stack_roots(ptr::addr_of_mut!((*tls).record), &stack_maps(), &*context);
        (*tls).record.context_valid.store(1, Ordering::Release);
        if (*tls)
            .runtime
            .as_ref()
            .is_none_or(|runtime| runtime.magic != RUNTIME_MAGIC)
        {
            fail();
        }
        if (*(*tls).runtime).collecting.load(Ordering::Acquire) != 0 {
            park_current(tls);
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn ysa_gc_collect_impl(context: *const SafepointContext) -> usize {
    if context.is_null() {
        fail();
    }
    // SAFETY: the assembly shim passes a complete context that remains live for this call.
    let context = unsafe { *context };
    let runtime = context_runtime(&context);
    let Some(runtime) = valid_runtime(runtime.cast()) else {
        fail();
    };
    let tls = current_tls();
    if tls.is_null() {
        fail();
    }
    // SAFETY: the current thread owns its record and context is live for this call.
    unsafe {
        (*(*tls).record.context.get()).clone_from(&context);
        snapshot_stack_roots(ptr::addr_of_mut!((*tls).record), &stack_maps(), &context);
        (*tls).record.context_valid.store(1, Ordering::Release);
        (*tls).record.state.store(THREAD_PARKED, Ordering::Release);
        futex_wake(ptr::addr_of!((*tls).record.state), usize::MAX);
        acquire_collection_exclusion(runtime.as_ptr());
    }
    // The exclusion word serializes collectors, so a failed transition is an invariant breach.
    let acquired = unsafe {
        (*runtime.as_ptr())
            .collecting
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    };
    if !acquired {
        fail();
    }
    // SAFETY: tls is the current live registration block.
    let collector_record = unsafe { ptr::addr_of_mut!((*tls).record) };
    unsafe {
        (*tls).record.state.store(THREAD_RUNNING, Ordering::Release);
        snapshot_stack_roots(collector_record, &stack_maps(), &context);
        (*tls).record.context_valid.store(1, Ordering::Release);
    }
    wait_for_other_threads(runtime.as_ptr(), collector_record);
    lock(unsafe { &(*runtime.as_ptr()).allocation_lock });
    // SAFETY: all managed threads are parked or outside managed code and allocation metadata is
    // locked against runtime allocation calls.
    unsafe {
        let mut allocation = (*runtime.as_ptr()).allocations;
        while let Some(current) = NonNull::new(allocation) {
            (*current.as_ptr()).marked = 0;
            (*current.as_ptr()).scanned = 0;
            allocation = (*current.as_ptr()).next;
        }
    }
    mark_thread_roots(runtime.as_ptr());
    trace_marked(runtime.as_ptr());
    let collected = sweep(runtime.as_ptr());
    unlock(unsafe { &(*runtime.as_ptr()).allocation_lock });
    // Publish completion before waking parked threads.
    unsafe {
        (*runtime.as_ptr()).collecting.store(0, Ordering::Release);
        (*tls).record.state.store(THREAD_RUNNING, Ordering::Release);
    }
    // SAFETY: runtime stays live until entry cleanup.
    let collecting = unsafe { ptr::addr_of!((*runtime.as_ptr()).collecting) };
    futex_wake(collecting, usize::MAX);
    wake_parked_threads(runtime.as_ptr());
    unsafe { release_collection_exclusion(runtime.as_ptr()) };
    collected
}

fn mark_thread_roots(runtime: *mut Runtime) {
    lock(unsafe { &(*runtime).thread_lock });
    // SAFETY: thread list mutation uses thread_lock. Each non-finished record has a frozen root
    // snapshot published before its non-running state.
    unsafe {
        let mut thread = (*runtime).threads;
        while let Some(record) = NonNull::new(thread) {
            if (*record.as_ptr()).state.load(Ordering::Acquire) != THREAD_FINISHED
                && (*record.as_ptr()).context_valid.load(Ordering::Acquire) != 0
            {
                let snapshot = &*(*record.as_ptr()).roots.get();
                for index in 0..snapshot.len {
                    mark_address(runtime, snapshot.values.add(index).read());
                }
            }
            thread = (*record.as_ptr()).next;
        }
    }
    unlock(unsafe { &(*runtime).thread_lock });
}

fn snapshot_stack_roots(thread: *mut ThreadRecord, maps: &StackMaps, context: &SafepointContext) {
    if thread.is_null() {
        fail();
    }
    // SAFETY: only the owning stopped thread updates its snapshot.
    let snapshot = unsafe { &mut *(*thread).roots.get() };
    snapshot.len = 0;
    let mut append = |root| push_root(snapshot, root);
    let Some(immediate_record) = maps.find_record(context.return_address) else {
        fail();
    };
    resolve_record(
        maps,
        &immediate_record,
        |register| context_register(context, register),
        &mut append,
    );
    #[cfg(target_arch = "aarch64")]
    let mut continuation_sp = context.sp;
    #[cfg(target_arch = "aarch64")]
    let mut current_stack_size = immediate_record.stack_size;

    let mut frame = context_frame_pointer(context);
    let mut depth = 0usize;
    while frame != 0 && depth < 4096 {
        // SAFETY: generated GC functions force frame pointers. A corrupt or non-monotonic chain
        // is rejected before following another pointer.
        let (parent, return_address) = unsafe {
            let words = frame as *const usize;
            (words.read(), words.add(1).read())
        };
        if return_address == 0 || parent <= frame {
            break;
        }
        if let Some(record) = maps.find_record(return_address) {
            #[cfg(target_arch = "x86_64")]
            let caller_sp = ancestor_stack_pointer(parent, record.stack_size);
            #[cfg(target_arch = "aarch64")]
            let caller_sp = {
                continuation_sp = continuation_sp
                    .checked_add(current_stack_size)
                    .unwrap_or_else(|| fail());
                current_stack_size = record.stack_size;
                continuation_sp
            };
            resolve_record(
                maps,
                &record,
                |register| ancestor_register(register, parent, caller_sp),
                &mut append,
            );
        } else {
            break;
        }
        frame = parent;
        depth += 1;
    }
}

fn resolve_record(
    maps: &StackMaps,
    record: &RecordMatch,
    mut register_value: impl FnMut(u16) -> Option<usize>,
    visit: &mut impl FnMut(usize),
) {
    let offset = record.record_offset;
    let location_count = maps.u16(offset + 14) as usize;
    if location_count < 3 {
        fail();
    }
    let locations = offset + 16;
    let deopt = maps.location(locations + 24);
    let Some(deopt_count) = maps.constant_value(record, deopt) else {
        fail();
    };
    let Some(relocation_start) = 3usize.checked_add(deopt_count) else {
        fail();
    };
    if relocation_start > location_count || !(location_count - relocation_start).is_multiple_of(2) {
        fail();
    }
    let mut index = relocation_start;
    while index < location_count {
        let base = maps.location(locations + index * 12);
        let derived = maps.location(locations + (index + 1) * 12);
        if base.size as usize != size_of::<usize>() || derived.size as usize != size_of::<usize>() {
            fail();
        }
        let root = maps
            .resolve_location(record, base, &mut register_value)
            .filter(|value| *value != 0)
            .or_else(|| {
                maps.resolve_location(record, derived, &mut register_value)
                    .filter(|value| *value != 0)
            });
        if let Some(root) = root {
            visit(root);
        }
        index += 2;
    }
}

fn trace_marked(runtime: *mut Runtime) {
    loop {
        let mut found = false;
        // SAFETY: allocation headers stay mapped until sweep, which runs after tracing finishes.
        unsafe {
            let mut allocation = (*runtime).allocations;
            while let Some(current) = NonNull::new(allocation) {
                let entry = current.as_ptr();
                if (*entry).marked != 0 && (*entry).scanned == 0 {
                    (*entry).scanned = 1;
                    found = true;
                    if let Some(trace) = (*entry).trace {
                        let mut context = MarkContext { runtime };
                        trace(
                            ptr::from_mut(&mut context).cast(),
                            (*entry).element_count,
                            (*entry).payload.cast(),
                        );
                    }
                }
                allocation = (*entry).next;
            }
        }
        if !found {
            break;
        }
    }
}

fn sweep(runtime: *mut Runtime) -> usize {
    let mut collected = 0usize;
    // SAFETY: link always points either at runtime.allocations or a mapped Allocation.next field.
    unsafe {
        let mut link = ptr::addr_of_mut!((*runtime).allocations);
        while let Some(current) = NonNull::new(*link) {
            let entry = current.as_ptr();
            if (*entry).marked == 0 {
                *link = (*entry).next;
                let mapping_len = (*entry).mapping_len;
                unmap(entry.cast(), mapping_len);
                collected = collected.saturating_add(1);
            } else {
                (*entry).marked = 0;
                (*entry).scanned = 0;
                link = ptr::addr_of_mut!((*entry).next);
            }
        }
    }
    collected
}

fn mark_address(runtime: *mut Runtime, address: usize) {
    if runtime.is_null() {
        fail();
    }
    // SAFETY: runtime is validated at every public entry and collection does not mutate the list.
    unsafe {
        let mut allocation = (*runtime).allocations;
        while let Some(current) = NonNull::new(allocation) {
            let entry = current.as_ptr();
            let start = (*entry).payload.addr();
            let end = start.saturating_add((*entry).size);
            if address >= start && address < end {
                (*entry).marked = 1;
                return;
            }
            allocation = (*entry).next;
        }
    }
}

impl StackMaps {
    fn parse(bytes: &'static [u8]) -> Option<Self> {
        let maps = Self { bytes };
        let mut offset = 0usize;
        let mut found = false;
        while offset < bytes.len() {
            let section = maps.section(offset)?;
            if section.end <= offset {
                return None;
            }
            found = true;
            offset = section.end;
        }
        found.then_some(maps)
    }

    fn section(&self, offset: usize) -> Option<StackMapSection> {
        if self.bytes.get(offset)? != &3
            || self.bytes.get(offset + 1)? != &0
            || read_u16(self.bytes, offset + 2)? != 0
        {
            return None;
        }
        let function_count = read_u32(self.bytes, offset + 4)? as usize;
        let constant_count = read_u32(self.bytes, offset + 8)? as usize;
        let record_count = read_u32(self.bytes, offset + 12)? as usize;
        let functions_offset = offset.checked_add(16)?;
        let constants_offset = functions_offset.checked_add(function_count.checked_mul(24)?)?;
        let records_offset = constants_offset.checked_add(constant_count.checked_mul(8)?)?;
        if records_offset > self.bytes.len() {
            return None;
        }
        let mut end = records_offset;
        for _ in 0..record_count {
            end = self.next_record(end)?;
        }
        Some(StackMapSection {
            function_count,
            constant_count,
            record_count,
            functions_offset,
            constants_offset,
            records_offset,
            end,
        })
    }

    fn find_record(&self, pc: usize) -> Option<RecordMatch> {
        let mut section_offset = 0usize;
        while section_offset < self.bytes.len() {
            let section = self.section(section_offset)?;
            let mut record_offset = section.records_offset;
            let mut seen_records = 0usize;
            for function_index in 0..section.function_count {
                let function = section.functions_offset + function_index * 24;
                let address = usize::try_from(self.u64(function)).ok()?;
                let stack_size = usize::try_from(self.u64(function + 8)).ok()?;
                let count = usize::try_from(self.u64(function + 16)).ok()?;
                for _ in 0..count {
                    if seen_records >= section.record_count {
                        return None;
                    }
                    let instruction_offset = self.u32(record_offset + 8) as usize;
                    if address.checked_add(instruction_offset) == Some(pc) {
                        return Some(RecordMatch {
                            record_offset,
                            stack_size,
                            constant_count: section.constant_count,
                            constants_offset: section.constants_offset,
                        });
                    }
                    record_offset = self.next_record(record_offset)?;
                    seen_records += 1;
                }
            }
            if seen_records != section.record_count {
                return None;
            }
            section_offset = section.end;
        }
        None
    }

    fn next_record(&self, offset: usize) -> Option<usize> {
        let locations = self.u16(offset.checked_add(14)?) as usize;
        let after_locations = offset
            .checked_add(16)?
            .checked_add(locations.checked_mul(12)?)?;
        let live_out_header = align_up(after_locations, 8)?;
        let live_out_count = self.u16(live_out_header + 2) as usize;
        let after_live_outs = live_out_header
            .checked_add(4)?
            .checked_add(live_out_count.checked_mul(4)?)?;
        align_up(after_live_outs, 8).filter(|end| *end <= self.bytes.len())
    }

    fn location(&self, offset: usize) -> Location {
        let kind = match self.byte(offset) {
            1 => LocationKind::Register,
            2 => LocationKind::Direct,
            3 => LocationKind::Indirect,
            4 => LocationKind::Constant,
            5 => LocationKind::ConstIndex,
            _ => fail(),
        };
        Location {
            kind,
            size: self.u16(offset + 2),
            register: self.u16(offset + 4),
            value: self.i32(offset + 8),
        }
    }

    fn constant_value(&self, record: &RecordMatch, location: Location) -> Option<usize> {
        match location.kind {
            LocationKind::Constant => usize::try_from(location.value).ok(),
            LocationKind::ConstIndex => usize::try_from(location.value)
                .ok()
                .filter(|index| *index < record.constant_count)
                .and_then(|index| {
                    usize::try_from(self.u64(record.constants_offset + index * 8)).ok()
                }),
            _ => None,
        }
    }

    fn resolve_location(
        &self,
        record: &RecordMatch,
        location: Location,
        register_value: &mut impl FnMut(u16) -> Option<usize>,
    ) -> Option<usize> {
        match location.kind {
            LocationKind::Register => register_value(location.register),
            LocationKind::Direct => register_value(location.register)
                .map(|base| base.wrapping_add_signed(location.value as isize)),
            LocationKind::Indirect => {
                let base = register_value(location.register)?;
                let address = base.wrapping_add_signed(location.value as isize);
                // SAFETY: the stack map describes a live pointer-sized slot in the captured frame.
                Some(unsafe { (address as *const usize).read() })
            }
            LocationKind::Constant | LocationKind::ConstIndex => {
                self.constant_value(record, location)
            }
        }
    }

    fn byte(&self, offset: usize) -> u8 {
        self.bytes.get(offset).copied().unwrap_or_else(|| fail())
    }

    fn u16(&self, offset: usize) -> u16 {
        read_u16(self.bytes, offset).unwrap_or_else(|| fail())
    }

    fn u32(&self, offset: usize) -> u32 {
        read_u32(self.bytes, offset).unwrap_or_else(|| fail())
    }

    fn i32(&self, offset: usize) -> i32 {
        i32::from_le_bytes(self.bytes_at::<4>(offset))
    }

    fn u64(&self, offset: usize) -> u64 {
        u64::from_le_bytes(self.bytes_at::<8>(offset))
    }

    fn bytes_at<const N: usize>(&self, offset: usize) -> [u8; N] {
        self.bytes
            .get(offset..offset.saturating_add(N))
            .and_then(|bytes| bytes.try_into().ok())
            .unwrap_or_else(|| fail())
    }
}

fn stack_maps() -> StackMaps {
    // SAFETY: the linker script defines these symbols around a retained read-only section.
    let bytes = unsafe {
        let start = ptr::addr_of!(__ysa_stackmaps_start).addr();
        let end = ptr::addr_of!(__ysa_stackmaps_end).addr();
        if end < start {
            fail();
        }
        core::slice::from_raw_parts(start as *const u8, end - start)
    };
    StackMaps::parse(bytes).unwrap_or_else(|| fail())
}

fn valid_runtime(runtime: *mut c_void) -> Option<NonNull<Runtime>> {
    let runtime = NonNull::new(runtime.cast::<Runtime>())?;
    // SAFETY: runtime handles originate from mmap and remain mapped until entry cleanup.
    (unsafe { runtime.as_ref().magic } == RUNTIME_MAGIC).then_some(runtime)
}

fn normalize_alignment(align: usize) -> Option<usize> {
    if align == 0 {
        return Some(1);
    }
    align.is_power_of_two().then_some(align)
}

fn align_up(value: usize, align: usize) -> Option<usize> {
    debug_assert!(align.is_power_of_two());
    value.checked_add(align - 1).map(|sum| sum & !(align - 1))
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memcpy(destination: *mut u8, source: *const u8, count: usize) -> *mut u8 {
    let mut index = 0usize;
    while index < count {
        // SAFETY: the caller guarantees both ranges are valid for count bytes and do not overlap.
        unsafe {
            destination
                .add(index)
                .write_volatile(source.add(index).read_volatile());
        }
        index += 1;
    }
    destination
}

#[unsafe(no_mangle)]
unsafe extern "C" fn memmove(destination: *mut u8, source: *const u8, count: usize) -> *mut u8 {
    if destination.addr() <= source.addr() {
        // SAFETY: forward copying is valid when the destination begins before the source.
        return unsafe { memcpy(destination, source, count) };
    }
    let mut index = count;
    while index != 0 {
        index -= 1;
        // SAFETY: reverse copying preserves overlapping ranges when destination follows source.
        unsafe {
            destination
                .add(index)
                .write_volatile(source.add(index).read_volatile());
        }
    }
    destination
}

#[unsafe(no_mangle)]
unsafe extern "C" fn strlen(value: *const u8) -> usize {
    let mut length = 0usize;
    // SAFETY: the C ABI requires value to reference a terminated byte string.
    while unsafe { value.add(length).read_volatile() } != 0 {
        length += 1;
    }
    length
}

#[cfg(target_arch = "aarch64")]
#[unsafe(no_mangle)]
extern "C" fn getauxval(_kind: usize) -> usize {
    // compiler-builtins uses this only to select optional CPU-feature implementations. Returning
    // no optional features selects the architecture baseline, which is valid on every target CPU.
    0
}

#[cfg(target_arch = "x86_64")]
fn context_runtime(context: &SafepointContext) -> *mut Runtime {
    context.rdi as *mut Runtime
}

#[cfg(target_arch = "aarch64")]
fn context_runtime(context: &SafepointContext) -> *mut Runtime {
    context.registers[0] as *mut Runtime
}

#[cfg(target_arch = "x86_64")]
fn context_frame_pointer(context: &SafepointContext) -> usize {
    context.rbp
}

#[cfg(target_arch = "aarch64")]
fn context_frame_pointer(context: &SafepointContext) -> usize {
    context.registers[29]
}

#[cfg(target_arch = "x86_64")]
fn context_register(context: &SafepointContext, register: u16) -> Option<usize> {
    Some(match register {
        0 => context.rax,
        1 => context.rdx,
        2 => context.rcx,
        3 => context.rbx,
        4 => context.rsi,
        5 => context.rdi,
        6 => context.rbp,
        7 => context.rsp,
        8 => context.r8,
        9 => context.r9,
        10 => context.r10,
        11 => context.r11,
        12 => context.r12,
        13 => context.r13,
        14 => context.r14,
        15 => context.r15,
        16 => context.return_address,
        _ => return None,
    })
}

#[cfg(target_arch = "aarch64")]
fn context_register(context: &SafepointContext, register: u16) -> Option<usize> {
    match register {
        0..=30 => context.registers.get(register as usize).copied(),
        31 => Some(context.sp),
        _ => None,
    }
}

#[cfg(target_arch = "x86_64")]
fn ancestor_stack_pointer(frame: usize, stack_size: usize) -> usize {
    frame
        .checked_sub(stack_size.saturating_sub(size_of::<usize>()))
        .unwrap_or_else(|| fail())
}

#[cfg(target_arch = "x86_64")]
fn ancestor_register(register: u16, frame: usize, stack_pointer: usize) -> Option<usize> {
    match register {
        6 => Some(frame),
        7 => Some(stack_pointer),
        _ => None,
    }
}

#[cfg(target_arch = "aarch64")]
fn ancestor_register(register: u16, frame: usize, stack_pointer: usize) -> Option<usize> {
    match register {
        29 => Some(frame),
        31 => Some(stack_pointer),
        _ => None,
    }
}

fn current_tls() -> *mut ThreadLocal {
    let pointer = thread_pointer();
    if pointer == 0 {
        ptr::null_mut()
    } else {
        pointer as *mut ThreadLocal
    }
}

fn zero_context() -> SafepointContext {
    // SAFETY: SafepointContext contains only integer machine registers and zero is valid.
    unsafe { core::mem::zeroed() }
}

const fn empty_root_snapshot() -> RootSnapshot {
    RootSnapshot {
        values: ptr::null_mut(),
        len: 0,
        mapping_len: 0,
    }
}

fn push_root(snapshot: &mut RootSnapshot, root: usize) {
    let capacity = snapshot.mapping_len / size_of::<usize>();
    if snapshot.len == capacity {
        let required = snapshot
            .len
            .checked_add(1)
            .and_then(|count| count.checked_mul(size_of::<usize>()))
            .unwrap_or_else(|| fail());
        let doubled = snapshot
            .mapping_len
            .checked_mul(2)
            .unwrap_or_else(|| fail());
        let new_mapping_len =
            align_up(required.max(PAGE_SIZE).max(doubled), PAGE_SIZE).unwrap_or_else(|| fail());
        let Some(mapping) = map_zeroed(new_mapping_len) else {
            fail();
        };
        let new_values = mapping.cast::<usize>().as_ptr();
        if !snapshot.values.is_null() {
            // SAFETY: both mappings hold at least snapshot.len initialized words and do not
            // overlap. The old mapping remains live until after the copy.
            unsafe {
                ptr::copy_nonoverlapping(snapshot.values, new_values, snapshot.len);
                unmap(snapshot.values.cast(), snapshot.mapping_len);
            }
        }
        snapshot.values = new_values;
        snapshot.mapping_len = new_mapping_len;
    }
    // SAFETY: capacity was established above and this thread exclusively owns the snapshot.
    unsafe { snapshot.values.add(snapshot.len).write(root) };
    snapshot.len += 1;
}

unsafe fn release_root_snapshot(record: *mut ThreadRecord) {
    if record.is_null() {
        fail();
    }
    // SAFETY: the record has been removed from the runtime list and cannot be observed again.
    unsafe {
        let snapshot = &mut *(*record).roots.get();
        if !snapshot.values.is_null() {
            unmap(snapshot.values.cast(), snapshot.mapping_len);
        }
        *snapshot = empty_root_snapshot();
        (*record).context_valid.store(0, Ordering::Release);
    }
}

fn lock(word: &AtomicU32) {
    loop {
        if word
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return;
        }
        futex_wait(ptr::from_ref(word), 1);
    }
}

fn unlock(word: &AtomicU32) {
    word.store(0, Ordering::Release);
    futex_wake(ptr::from_ref(word), 1);
}

unsafe fn add_thread(runtime: *mut Runtime, record: *mut ThreadRecord) {
    // SAFETY: caller provides initialized live objects. thread_lock serializes list mutation.
    unsafe {
        lock(&(*runtime).thread_lock);
        (*record).next = (*runtime).threads;
        (*runtime).threads = record;
        unlock(&(*runtime).thread_lock);
    }
}

unsafe fn remove_thread(runtime: *mut Runtime, record: *mut ThreadRecord) {
    // SAFETY: caller owns record and waits for active collection before removing it.
    unsafe {
        wait_for_collection(runtime);
        lock(&(*runtime).thread_lock);
        let mut link = ptr::addr_of_mut!((*runtime).threads);
        while let Some(current) = NonNull::new(*link) {
            if current.as_ptr() == record {
                *link = (*record).next;
                unlock(&(*runtime).thread_lock);
                return;
            }
            link = ptr::addr_of_mut!((*current.as_ptr()).next);
        }
        unlock(&(*runtime).thread_lock);
        fail();
    }
}

unsafe fn add_worker(runtime: *mut Runtime, control: *mut ThreadControl) {
    // SAFETY: caller provides initialized live objects. worker_lock serializes list mutation.
    unsafe {
        lock(&(*runtime).worker_lock);
        (*control).next = (*runtime).workers;
        (*runtime).workers = control;
        unlock(&(*runtime).worker_lock);
    }
}

enum WorkerClaim {
    Claimed(NonNull<ThreadControl>),
    Missing,
    Current,
}

fn take_worker(runtime: *mut Runtime, id: u64) -> WorkerClaim {
    // SAFETY: valid_runtime established runtime and worker_lock protects every list link.
    unsafe {
        lock(&(*runtime).worker_lock);
        let mut link = ptr::addr_of_mut!((*runtime).workers);
        while let Some(current) = NonNull::new(*link) {
            if (*current.as_ptr()).id == id {
                let current_tls = current_tls();
                if !current_tls.is_null()
                    && ptr::eq(current_tls, ptr::addr_of_mut!((*current.as_ptr()).tls))
                {
                    unlock(&(*runtime).worker_lock);
                    return WorkerClaim::Current;
                }
                *link = (*current.as_ptr()).next;
                unlock(&(*runtime).worker_lock);
                return WorkerClaim::Claimed(current);
            }
            link = ptr::addr_of_mut!((*current.as_ptr()).next);
        }
        unlock(&(*runtime).worker_lock);
    }
    WorkerClaim::Missing
}

unsafe fn park_current(tls: *mut ThreadLocal) {
    // SAFETY: tls is owned by the current registered thread.
    unsafe {
        let runtime = (*tls).runtime;
        (*tls).record.state.store(THREAD_PARKED, Ordering::Release);
        futex_wake(ptr::addr_of!((*tls).record.state), usize::MAX);
        while (*runtime).collecting.load(Ordering::Acquire) != 0 {
            futex_wait(ptr::addr_of!((*runtime).collecting), 1);
        }
        enter_managed(tls);
    }
}

unsafe fn enter_managed(tls: *mut ThreadLocal) {
    // SAFETY: tls is owned by the current registered thread and keeps runtime live.
    unsafe {
        let runtime = (*tls).runtime;
        loop {
            wait_for_collection(runtime);
            (*tls).record.state.store(THREAD_RUNNING, Ordering::Release);
            if (*runtime).collecting.load(Ordering::Acquire) == 0 {
                (*tls).record.context_valid.store(0, Ordering::Release);
                (*(*tls).record.roots.get()).len = 0;
                return;
            }
            (*tls).record.state.store(THREAD_PARKED, Ordering::Release);
            futex_wake(ptr::addr_of!((*tls).record.state), usize::MAX);
        }
    }
}

unsafe fn begin_unsafe_ffi(runtime: *mut Runtime) {
    // SAFETY: the registered caller keeps runtime live.
    unsafe {
        loop {
            let current = (*runtime).unsafe_ffi.load(Ordering::Acquire);
            if current & COLLECTOR_EXCLUSION != 0 {
                futex_wait(ptr::addr_of!((*runtime).unsafe_ffi), current);
                continue;
            }
            if current == UNSAFE_FFI_COUNT_MASK {
                fail();
            }
            if (*runtime)
                .unsafe_ffi
                .compare_exchange(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return;
            }
        }
    }
}

unsafe fn end_unsafe_ffi(runtime: *mut Runtime) {
    // SAFETY: the registered caller keeps runtime live.
    unsafe {
        loop {
            let current = (*runtime).unsafe_ffi.load(Ordering::Acquire);
            if current == 0 || current & COLLECTOR_EXCLUSION != 0 {
                fail();
            }
            if (*runtime)
                .unsafe_ffi
                .compare_exchange(current, current - 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                if current == 1 {
                    futex_wake(ptr::addr_of!((*runtime).unsafe_ffi), usize::MAX);
                }
                return;
            }
        }
    }
}

unsafe fn acquire_collection_exclusion(runtime: *mut Runtime) {
    // SAFETY: the collector keeps runtime live.
    unsafe {
        loop {
            let current = (*runtime).unsafe_ffi.load(Ordering::Acquire);
            if current == 0
                && (*runtime)
                    .unsafe_ffi
                    .compare_exchange(0, COLLECTOR_EXCLUSION, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                return;
            }
            futex_wait(ptr::addr_of!((*runtime).unsafe_ffi), current);
        }
    }
}

unsafe fn release_collection_exclusion(runtime: *mut Runtime) {
    // SAFETY: only the active collector owns the exclusion bit.
    unsafe {
        if (*runtime)
            .unsafe_ffi
            .compare_exchange(COLLECTOR_EXCLUSION, 0, Ordering::Release, Ordering::Acquire)
            .is_err()
        {
            fail();
        }
        futex_wake(ptr::addr_of!((*runtime).unsafe_ffi), usize::MAX);
    }
}

unsafe fn wait_for_collection(runtime: *mut Runtime) {
    // SAFETY: callers keep runtime alive for this wait.
    unsafe {
        while (*runtime).collecting.load(Ordering::Acquire) != 0 {
            futex_wait(ptr::addr_of!((*runtime).collecting), 1);
        }
    }
}

fn wait_for_other_threads(runtime: *mut Runtime, collector: *mut ThreadRecord) {
    loop {
        let mut waiting = ptr::null::<AtomicU32>();
        lock(unsafe { &(*runtime).thread_lock });
        // SAFETY: the thread list is stable while thread_lock is held.
        unsafe {
            let mut thread = (*runtime).threads;
            while let Some(record) = NonNull::new(thread) {
                if record.as_ptr() != collector
                    && (*record.as_ptr()).state.load(Ordering::Acquire) == THREAD_RUNNING
                {
                    waiting = ptr::addr_of!((*record.as_ptr()).state);
                    break;
                }
                thread = (*record.as_ptr()).next;
            }
        }
        unlock(unsafe { &(*runtime).thread_lock });
        if waiting.is_null() {
            return;
        }
        futex_wait(waiting, THREAD_RUNNING);
    }
}

fn wake_parked_threads(runtime: *mut Runtime) {
    lock(unsafe { &(*runtime).thread_lock });
    // SAFETY: list is stable under thread_lock and futex wake does not dereference after return.
    unsafe {
        let mut thread = (*runtime).threads;
        while let Some(record) = NonNull::new(thread) {
            futex_wake(ptr::addr_of!((*record.as_ptr()).state), usize::MAX);
            thread = (*record.as_ptr()).next;
        }
    }
    unlock(unsafe { &(*runtime).thread_lock });
}

fn spawn_thread(
    runtime: *mut Runtime,
    start: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
    argument: *mut c_void,
    out: *mut u64,
) -> i32 {
    let Ok(worker_id) =
        NEXT_PUBLIC_HANDLE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(1)
        })
    else {
        return 11;
    };
    let Some(mapping) = map_zeroed(THREAD_MAPPING_BYTES) else {
        return 12;
    };
    let guard = mapping.addr().get() + THREAD_CONTROL_BYTES;
    if syscall3(mprotect_number(), guard, THREAD_GUARD_BYTES, 0) != 0 {
        // SAFETY: mapping was created above and has not escaped.
        unsafe { unmap(mapping.as_ptr(), THREAD_MAPPING_BYTES) };
        return 12;
    }
    let control = mapping.cast::<ThreadControl>();
    // SAFETY: the control area precedes the protected guard and is writable.
    unsafe {
        control.write(ThreadControl {
            join_word: AtomicU32::new(1),
            registered: AtomicU32::new(0),
            id: worker_id,
            next: ptr::null_mut(),
            runtime,
            start,
            argument,
            tls: ThreadLocal {
                runtime,
                previous_thread_pointer: 0,
                record: ThreadRecord {
                    next: ptr::null_mut(),
                    state: AtomicU32::new(THREAD_EXITED),
                    context_valid: AtomicU32::new(0),
                    context: core::cell::UnsafeCell::new(zero_context()),
                    roots: core::cell::UnsafeCell::new(empty_root_snapshot()),
                },
            },
        });
        let stack_top = mapping.as_ptr().add(THREAD_MAPPING_BYTES);
        #[cfg(target_arch = "x86_64")]
        let child_stack = stack_top.sub(size_of::<usize>());
        #[cfg(target_arch = "aarch64")]
        let child_stack = stack_top.sub(16);
        child_stack
            .cast::<*mut ThreadControl>()
            .write_unaligned(control.as_ptr());
        let result = ysa_kernel_gc_clone(
            THREAD_FLAGS,
            child_stack,
            ptr::addr_of_mut!((*control.as_ptr()).join_word),
            ptr::addr_of_mut!((*control.as_ptr()).tls),
        );
        if result < 0 {
            unmap(mapping.as_ptr(), THREAD_MAPPING_BYTES);
            return i32::try_from(-result).unwrap_or(22);
        }
        add_worker(runtime, control.as_ptr());
        while (*control.as_ptr()).registered.load(Ordering::Acquire) == 0 {
            futex_wait(ptr::addr_of!((*control.as_ptr()).registered), 0);
        }
        out.write(worker_id);
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ysa_kernel_gc_thread_entry(control: *mut ThreadControl) -> ! {
    if control.is_null() {
        fail();
    }
    // SAFETY: clone receives the control pointer from the pre-seeded child stack. The joiner does
    // not unmap it until the kernel clears join_word after this thread exits.
    unsafe {
        let tls = ptr::addr_of_mut!((*control).tls);
        add_thread((*control).runtime, ptr::addr_of_mut!((*tls).record));
        (*control).registered.store(1, Ordering::Release);
        futex_wake(ptr::addr_of!((*control).registered), 1);
        enter_managed(tls);
        ((*control).start)((*control).argument, (*control).runtime.cast());
        (*tls)
            .record
            .state
            .store(THREAD_FINISHED, Ordering::Release);
        futex_wake(ptr::addr_of!((*tls).record.state), usize::MAX);
        remove_thread((*control).runtime, ptr::addr_of_mut!((*tls).record));
        release_root_snapshot(ptr::addr_of_mut!((*tls).record));
    }
    thread_exit(0)
}

fn futex_wait(word: *const AtomicU32, expected: u32) {
    let _ = syscall6(
        futex_number(),
        word.addr(),
        FUTEX_WAIT,
        expected as usize,
        0,
        0,
        0,
    );
}

fn futex_wake(word: *const AtomicU32, count: usize) {
    let _ = syscall6(futex_number(), word.addr(), FUTEX_WAKE, count, 0, 0, 0);
}

fn thread_exit(status: usize) -> ! {
    let _ = syscall1(exit_number(), status);
    fail()
}

#[cfg(target_arch = "x86_64")]
fn thread_pointer() -> usize {
    let mut value = 0usize;
    // SAFETY: arch_prctl with ARCH_GET_FS writes one machine word to the supplied pointer.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") 158usize => _,
            in("rdi") 0x1003usize,
            in("rsi") ptr::from_mut(&mut value),
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    value
}

#[cfg(target_arch = "x86_64")]
unsafe fn set_thread_pointer(value: usize) {
    let result: isize;
    // SAFETY: the caller supplies a live TLS page or restores the previously queried FS base.
    unsafe {
        asm!(
            "syscall",
            inlateout("rax") 158isize => result,
            in("rdi") 0x1002usize,
            in("rsi") value,
            lateout("rcx") _,
            lateout("r11") _,
            options(nostack),
        );
    }
    if result != 0 {
        fail();
    }
}

#[cfg(target_arch = "aarch64")]
fn thread_pointer() -> usize {
    let value: usize;
    // SAFETY: reading TPIDR_EL0 is the Linux userspace thread-pointer convention.
    unsafe {
        asm!("mrs {value}, tpidr_el0", value = out(reg) value, options(nostack, preserves_flags));
    };
    value
}

#[cfg(target_arch = "aarch64")]
unsafe fn set_thread_pointer(value: usize) {
    // SAFETY: the caller supplies a live TLS page or restores the previously read thread pointer.
    unsafe {
        asm!("msr tpidr_el0, {value}", value = in(reg) value, options(nostack, preserves_flags));
    };
}

fn map_zeroed(length: usize) -> Option<NonNull<u8>> {
    let result = syscall6(
        mmap_number(),
        0,
        length,
        PROT_READ_WRITE,
        MAP_PRIVATE_ANONYMOUS,
        usize::MAX,
        0,
    );
    if (-4095..0).contains(&result) {
        None
    } else {
        NonNull::new(result.cast_unsigned() as *mut u8)
    }
}

unsafe fn unmap(address: *mut u8, length: usize) {
    let result = syscall2(munmap_number(), address.addr(), length);
    if result != 0 {
        fail();
    }
}

fn fail() -> ! {
    fail_with(b"ysa kernel GC runtime invariant failure\n")
}

fn fail_with(message: &[u8]) -> ! {
    let _ = syscall3(write_number(), 2, message.as_ptr().addr(), message.len());
    exit_group(EXIT_RUNTIME_FAILURE)
}

fn exit_group(status: usize) -> ! {
    let _ = syscall1(exit_group_number(), status);
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(target_arch = "x86_64")]
const fn write_number() -> usize {
    1
}
#[cfg(target_arch = "aarch64")]
const fn write_number() -> usize {
    64
}

#[cfg(target_arch = "x86_64")]
const fn mmap_number() -> usize {
    9
}
#[cfg(target_arch = "aarch64")]
const fn mmap_number() -> usize {
    222
}
#[cfg(target_arch = "x86_64")]
const fn munmap_number() -> usize {
    11
}
#[cfg(target_arch = "aarch64")]
const fn munmap_number() -> usize {
    215
}
#[cfg(target_arch = "x86_64")]
const fn exit_group_number() -> usize {
    231
}
#[cfg(target_arch = "aarch64")]
const fn exit_group_number() -> usize {
    94
}
#[cfg(target_arch = "x86_64")]
const fn exit_number() -> usize {
    60
}
#[cfg(target_arch = "aarch64")]
const fn exit_number() -> usize {
    93
}
#[cfg(target_arch = "x86_64")]
const fn futex_number() -> usize {
    202
}
#[cfg(target_arch = "aarch64")]
const fn futex_number() -> usize {
    98
}
#[cfg(target_arch = "x86_64")]
const fn mprotect_number() -> usize {
    10
}
#[cfg(target_arch = "aarch64")]
const fn mprotect_number() -> usize {
    226
}

#[cfg(target_arch = "x86_64")]
fn syscall1(number: usize, first: usize) -> isize {
    let result: isize;
    // SAFETY: this is the Linux x86-64 syscall ABI and all pointers are validated by callers.
    unsafe {
        asm!("syscall", inlateout("rax") number.cast_signed() => result, in("rdi") first, lateout("rcx") _, lateout("r11") _, options(nostack));
    };
    result
}

#[cfg(target_arch = "aarch64")]
fn syscall1(number: usize, first: usize) -> isize {
    let result: isize;
    // SAFETY: this is the Linux AArch64 syscall ABI and all pointers are validated by callers.
    unsafe {
        asm!("svc #0", in("x8") number, inlateout("x0") first.cast_signed() => result, options(nostack));
    };
    result
}

#[cfg(target_arch = "x86_64")]
fn syscall2(number: usize, first: usize, second: usize) -> isize {
    let result: isize;
    // SAFETY: this is the Linux x86-64 syscall ABI and all pointers are validated by callers.
    unsafe {
        asm!("syscall", inlateout("rax") number.cast_signed() => result, in("rdi") first, in("rsi") second, lateout("rcx") _, lateout("r11") _, options(nostack));
    };
    result
}

#[cfg(target_arch = "x86_64")]
fn syscall3(number: usize, first: usize, second: usize, third: usize) -> isize {
    let result: isize;
    // SAFETY: this is the Linux x86-64 syscall ABI and all pointers are validated by callers.
    unsafe {
        asm!("syscall", inlateout("rax") number.cast_signed() => result, in("rdi") first, in("rsi") second, in("rdx") third, lateout("rcx") _, lateout("r11") _, options(nostack));
    };
    result
}

#[cfg(target_arch = "aarch64")]
fn syscall3(number: usize, first: usize, second: usize, third: usize) -> isize {
    let result: isize;
    // SAFETY: this is the Linux AArch64 syscall ABI and all pointers are validated by callers.
    unsafe {
        asm!("svc #0", in("x8") number, inlateout("x0") first.cast_signed() => result, in("x1") second, in("x2") third, options(nostack));
    };
    result
}

#[cfg(target_arch = "aarch64")]
fn syscall2(number: usize, first: usize, second: usize) -> isize {
    let result: isize;
    // SAFETY: this is the Linux AArch64 syscall ABI and all pointers are validated by callers.
    unsafe {
        asm!("svc #0", in("x8") number, inlateout("x0") first.cast_signed() => result, in("x1") second, options(nostack));
    };
    result
}

#[cfg(target_arch = "x86_64")]
fn syscall6(
    number: usize,
    first: usize,
    second: usize,
    third: usize,
    fourth: usize,
    fifth: usize,
    sixth: usize,
) -> isize {
    let result: isize;
    // SAFETY: this is the Linux x86-64 six-argument syscall ABI.
    unsafe {
        asm!("syscall", inlateout("rax") number.cast_signed() => result, in("rdi") first, in("rsi") second, in("rdx") third, in("r10") fourth, in("r8") fifth, in("r9") sixth, lateout("rcx") _, lateout("r11") _, options(nostack));
    };
    result
}

#[cfg(target_arch = "aarch64")]
fn syscall6(
    number: usize,
    first: usize,
    second: usize,
    third: usize,
    fourth: usize,
    fifth: usize,
    sixth: usize,
) -> isize {
    let result: isize;
    // SAFETY: this is the Linux AArch64 six-argument syscall ABI.
    unsafe {
        asm!("svc #0", in("x8") number, inlateout("x0") first.cast_signed() => result, in("x1") second, in("x2") third, in("x3") fourth, in("x4") fifth, in("x5") sixth, options(nostack));
    };
    result
}

const _: () = assert!(align_of::<Runtime>() <= PAGE_SIZE);
