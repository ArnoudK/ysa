//! Native thread creation that establishes GC registration before managed entry.

use std::{
    ffi::{c_int, c_void},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{
    RegisteredThread, SafepointContext, ThreadRecord, current_thread, runtime_from_handle,
    set_current_thread, with_threads_mut,
};

const INVALID_ARGUMENT: c_int = 22;
const DEADLOCK: c_int = 35;

// Handles can outlive a collector value, so identities must not restart when a runtime is replaced.
static NEXT_PUBLIC_HANDLE: AtomicU64 = AtomicU64::new(1);

type ManagedThreadStart = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
type NativeThreadStart = unsafe extern "C" fn(*mut c_void) -> *mut c_void;

struct RegistrationSignal {
    registered: Mutex<bool>,
    changed: Condvar,
}

struct ThreadStartContext {
    runtime_address: usize,
    start: ManagedThreadStart,
    arg_address: usize,
    registration: Arc<RegistrationSignal>,
}

unsafe extern "C" {
    fn pthread_create(
        thread: *mut u64,
        attr: *const c_void,
        start: Option<NativeThreadStart>,
        arg: *mut c_void,
    ) -> c_int;
    fn pthread_join(thread: u64, result: *mut *mut c_void) -> c_int;
    fn pthread_self() -> u64;
    fn pthread_equal(left: u64, right: u64) -> c_int;
}

/// Starts a native thread and waits until it is registered with `runtime`.
///
/// The generated entry has one source-visible userdata parameter followed by the hidden GC
/// runtime parameter. The caller must join the returned thread before destroying `runtime`.
#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_spawn_thread(
    runtime: *mut c_void,
    start: Option<ManagedThreadStart>,
    arg: *mut c_void,
    out: *mut u64,
) -> c_int {
    let (Some(start), false, false) = (start, runtime.is_null(), out.is_null()) else {
        return INVALID_ARGUMENT;
    };
    let runtime_ref = runtime_from_handle(runtime);
    let Ok(public_handle) =
        NEXT_PUBLIC_HANDLE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
            next.checked_add(1)
        })
    else {
        return 11;
    };
    let registration = Arc::new(RegistrationSignal {
        registered: Mutex::new(false),
        changed: Condvar::new(),
    });
    let context = Box::new(ThreadStartContext {
        runtime_address: runtime.addr(),
        start,
        arg_address: arg.addr(),
        registration: Arc::clone(&registration),
    });
    let context = Box::into_raw(context).cast::<c_void>();
    let mut handle = 0;
    // SAFETY: `out` is non-null, `context` owns a valid boxed start context, and the trampoline
    // consumes that box exactly once. A failed create does not transfer ownership.
    let status = unsafe {
        pthread_create(
            &raw mut handle,
            std::ptr::null(),
            Some(thread_trampoline),
            context,
        )
    };
    if status != 0 {
        // SAFETY: pthread_create failed, so no native thread can consume the context pointer.
        drop(unsafe { Box::from_raw(context.cast::<ThreadStartContext>()) });
        return status;
    }
    let mut spawned = match runtime_ref.spawned_threads.lock() {
        Ok(spawned) => spawned,
        Err(poisoned) => poisoned.into_inner(),
    };
    spawned.insert(public_handle, handle);
    drop(spawned);
    // SAFETY: out was validated above and pthread_create initialized handle.
    unsafe { out.write(public_handle) };

    let registered = match registration.registered.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let _registered = match registration
        .changed
        .wait_while(registered, |registered| !*registered)
    {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    0
}

/// Claims and joins one thread previously returned by [`ysa_gc_spawn_thread`].
#[unsafe(no_mangle)]
pub extern "C" fn ysa_gc_join_thread(runtime: *mut c_void, handle: u64) -> c_int {
    if runtime.is_null() {
        return INVALID_ARGUMENT;
    }
    let runtime = runtime_from_handle(runtime);
    let native_handle = {
        let mut spawned = match runtime.spawned_threads.lock() {
            Ok(spawned) => spawned,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(native_handle) = spawned.get(&handle).copied() else {
            return INVALID_ARGUMENT;
        };
        // SAFETY: pthread_self returns the caller identity and native_handle came from pthread_create.
        if unsafe { pthread_equal(pthread_self(), native_handle) } != 0 {
            return DEADLOCK;
        }
        spawned.remove(&handle)
    };
    let Some(native_handle) = native_handle else {
        return INVALID_ARGUMENT;
    };
    // SAFETY: the runtime registry proves this handle came from a successful pthread_create and
    // remove above grants this call exclusive join ownership.
    let status = unsafe { pthread_join(native_handle, std::ptr::null_mut()) };
    if status != 0 {
        let mut spawned = match runtime.spawned_threads.lock() {
            Ok(spawned) => spawned,
            Err(poisoned) => poisoned.into_inner(),
        };
        spawned.insert(handle, native_handle);
    }
    status
}

unsafe extern "C" fn thread_trampoline(context: *mut c_void) -> *mut c_void {
    // SAFETY: ysa_gc_spawn_thread supplies a uniquely owned Box and pthread calls this entry once.
    let context = unsafe { Box::from_raw(context.cast::<ThreadStartContext>()) };
    let runtime = std::ptr::with_exposed_provenance_mut(context.runtime_address);
    register_spawned_thread(runtime);
    {
        let mut registered = match context.registration.registered.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *registered = true;
        context.registration.changed.notify_one();
    }
    crate::ffi::ysa_gc_enter_managed();
    let arg = std::ptr::with_exposed_provenance_mut(context.arg_address);
    // SAFETY: MIR validation proves this is the code pointer of a GC-enabled procedure with the
    // exact `(userdata, hidden runtime)` native signature and the runtime remains alive until join.
    let result = unsafe { (context.start)(arg, runtime) };
    unregister_completed_thread(runtime);
    result
}

fn register_spawned_thread(runtime_handle: *mut c_void) {
    let runtime = runtime_from_handle(runtime_handle);
    assert!(
        current_thread().is_none(),
        "ysa GC spawned-thread trampoline was already registered"
    );
    let mut safepoint = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let thread_id = runtime.next_thread_id.fetch_add(1, Ordering::Relaxed);
    let parked = safepoint.collector_active;
    with_threads_mut(runtime, |threads| {
        threads.insert(
            thread_id,
            ThreadRecord {
                parked,
                exited: true,
                local_epoch: safepoint.requested_epoch,
                context: Some(SafepointContext::default()),
                roots: Vec::new(),
            },
        );
    });
    if parked {
        safepoint.parked_threads = safepoint.parked_threads.saturating_add(1);
        runtime.safepoint_cv.notify_all();
    }
    set_current_thread(Some(RegisteredThread {
        runtime: runtime_handle,
        thread_id,
    }));
}

fn unregister_completed_thread(runtime_handle: *mut c_void) {
    let runtime = runtime_from_handle(runtime_handle);
    let thread =
        current_thread().unwrap_or_else(|| panic!("ysa GC completed thread is not registered"));
    assert!(
        std::ptr::eq(thread.runtime, runtime_handle),
        "ysa GC completed thread used the wrong runtime"
    );
    let mut safepoint = match runtime.safepoint.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let mut newly_parked = false;
    with_threads_mut(runtime, |threads| {
        let record = threads
            .get_mut(&thread.thread_id)
            .unwrap_or_else(|| panic!("ysa GC completed thread record is missing"));
        record.exited = true;
        record.context = Some(SafepointContext::default());
        record.roots.clear();
        if safepoint.collector_active && !record.parked {
            record.parked = true;
            record.local_epoch = safepoint.requested_epoch;
            newly_parked = true;
        }
    });
    if newly_parked {
        safepoint.parked_threads = safepoint.parked_threads.saturating_add(1);
        runtime.safepoint_cv.notify_all();
    }
    while safepoint.collector_active {
        safepoint = match runtime.safepoint_cv.wait(safepoint) {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
    }
    with_threads_mut(runtime, |threads| {
        let removed = threads.remove(&thread.thread_id);
        assert!(removed.is_some(), "ysa GC completed thread record vanished");
    });
    set_current_thread(None);
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::c_void,
        sync::atomic::{AtomicBool, Ordering},
    };

    use super::{INVALID_ARGUMENT, ysa_gc_join_thread, ysa_gc_spawn_thread};
    use crate::ffi::{
        ysa_gc_current_thread_is_registered, ysa_gc_runtime_create, ysa_gc_runtime_destroy,
    };

    unsafe extern "C" fn registered_entry(arg: *mut c_void, _runtime: *mut c_void) -> *mut c_void {
        // SAFETY: the test passes a live AtomicBool and joins before its stack frame ends.
        let observed = unsafe { arg.cast::<AtomicBool>().as_ref() }
            .unwrap_or_else(|| panic!("missing registration observation"));
        observed.store(
            ysa_gc_current_thread_is_registered() == 1,
            Ordering::Release,
        );
        std::ptr::null_mut()
    }

    #[test]
    fn spawned_thread_is_registered_before_entry_and_unregistered_before_join() {
        let runtime = ysa_gc_runtime_create();
        let observed = AtomicBool::new(false);
        let mut handle = 0;
        let status = ysa_gc_spawn_thread(
            runtime,
            Some(registered_entry),
            std::ptr::from_ref(&observed).cast_mut().cast(),
            &raw mut handle,
        );
        assert_eq!(status, 0);
        assert_eq!(
            ysa_gc_join_thread(runtime, handle.wrapping_add(1)),
            INVALID_ARGUMENT
        );
        assert_eq!(ysa_gc_join_thread(runtime, handle), 0);
        assert_eq!(ysa_gc_join_thread(runtime, handle), INVALID_ARGUMENT);
        assert!(observed.load(Ordering::Acquire));
        ysa_gc_runtime_destroy(runtime);

        let replacement = ysa_gc_runtime_create();
        let mut replacement_handle = 0;
        assert_eq!(
            ysa_gc_spawn_thread(
                replacement,
                Some(registered_entry),
                std::ptr::from_ref(&observed).cast_mut().cast(),
                &raw mut replacement_handle,
            ),
            0
        );
        assert_eq!(ysa_gc_join_thread(replacement, handle), INVALID_ARGUMENT);
        assert_eq!(ysa_gc_join_thread(replacement, replacement_handle), 0);
        ysa_gc_runtime_destroy(replacement);
    }
}
