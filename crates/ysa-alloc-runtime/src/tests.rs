use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{
    Arc, Barrier, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use super::{
    SafepointContext, TraceVisitFn, await_all_threads_parked, current_safepoint_epoch,
    registered_thread_count, release_safepoint, request_safepoint, ysa_gc_alloc_raw,
    ysa_gc_allocation_count, ysa_gc_begin_unsafe_ffi, ysa_gc_end_unsafe_ffi, ysa_gc_enter_managed,
    ysa_gc_exit_managed, ysa_gc_realloc_raw, ysa_gc_register_current_thread,
    ysa_gc_registered_alignment_sum, ysa_gc_runtime_create, ysa_gc_runtime_destroy,
    ysa_gc_safepoint_poll_impl, ysa_gc_total_allocation_bytes, ysa_gc_unregister_current_thread,
};

fn test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[test]
fn shutdown_cancels_collection_waiting_for_an_ffi_borrow() {
    let runtime = Arc::new(super::GcRuntime::default());
    match runtime.ffi_exclusion.lock() {
        Ok(mut state) => state.unsafe_calls = 1,
        Err(poisoned) => poisoned.into_inner().unsafe_calls = 1,
    }
    let started = Arc::new(Barrier::new(2));
    let (finished, result) = std::sync::mpsc::channel();
    let worker_runtime = Arc::clone(&runtime);
    let worker_started = Arc::clone(&started);
    let worker = thread::spawn(move || {
        worker_started.wait();
        let canceled = super::acquire_collection_permission(&worker_runtime).is_none();
        finished
            .send(canceled)
            .unwrap_or_else(|error| panic!("cannot report shutdown result: {error}"));
    });
    started.wait();
    super::stop_background_worker(&runtime);
    assert_eq!(
        result.recv_timeout(std::time::Duration::from_secs(1)),
        Ok(true),
        "shutdown must release the collection waiter without ending the FFI borrow",
    );
    worker
        .join()
        .unwrap_or_else(|_| panic!("collection waiter panicked"));
}

#[test]
fn allocation_address_index_resolves_bases_interiors_and_boundaries() {
    let allocations = HashMap::from([
        (
            7,
            super::AllocationRecord {
                base: 0x1000,
                size: 0x20,
                align: 8,
                trace: None,
                element_count: 4,
            },
        ),
        (
            9,
            super::AllocationRecord {
                base: 0x2000,
                size: 0,
                align: 1,
                trace: None,
                element_count: 0,
            },
        ),
    ]);
    let index = super::AllocationAddressIndex::new(&allocations);
    assert_eq!(index.allocation_containing(0x1000), Some(7));
    assert_eq!(index.allocation_containing(0x101f), Some(7));
    assert_eq!(index.allocation_containing(0x1020), None);
    assert_eq!(index.allocation_containing(0x2000), Some(9));
    assert_eq!(index.allocation_containing(0x2001), None);
}

fn create_runtime() -> *mut c_void {
    ysa_gc_runtime_create()
}

fn destroy_runtime(runtime: *mut c_void) {
    ysa_gc_runtime_destroy(runtime);
}

#[test]
fn concurrent_allocations_track_size_and_alignment_metadata() {
    let _guard = match test_lock().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let runtime = create_runtime();
    let before = ysa_gc_allocation_count(runtime);
    let bytes_before = ysa_gc_total_allocation_bytes(runtime);
    let align_before = ysa_gc_registered_alignment_sum(runtime);
    let runtime_addr = runtime as usize;
    let threads = (0..4)
        .map(|index| {
            thread::spawn(move || {
                let ptr =
                    ysa_gc_alloc_raw(runtime_addr as *mut c_void, (index + 1) * 8, 8, None, 1);
                assert!(!ptr.is_null());
            })
        })
        .collect::<Vec<_>>();
    for thread in threads {
        thread
            .join()
            .unwrap_or_else(|_| panic!("allocation worker thread panicked"));
    }
    assert_eq!(ysa_gc_allocation_count(runtime), before + 4);
    assert_eq!(ysa_gc_total_allocation_bytes(runtime), bytes_before + 80);
    assert_eq!(ysa_gc_registered_alignment_sum(runtime), align_before + 32);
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
    ysa_gc_unregister_current_thread(runtime);
    assert_eq!(registered_thread_count(runtime_ref), before);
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
    let before_epoch = current_safepoint_epoch(runtime_ref);
    let epoch = request_safepoint(runtime_ref);
    poll_requested.store(true, Ordering::SeqCst);
    await_all_threads_parked(
        runtime_ref,
        epoch,
        super::current_thread_id()
            .unwrap_or_else(|| panic!("test collector thread must be registered")),
        SafepointContext::default(),
    );
    release_safepoint(runtime_ref, epoch);
    assert_eq!(current_safepoint_epoch(runtime_ref), before_epoch + 1);
    handle
        .join()
        .unwrap_or_else(|_| panic!("safepoint polling worker thread panicked"));
    ysa_gc_unregister_current_thread(runtime);
    destroy_runtime(runtime);
}

#[test]
fn exited_thread_is_a_frozen_root_participant() {
    let _guard = match test_lock().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let runtime = create_runtime();
    let runtime_ref = super::runtime_from_handle(runtime);
    ysa_gc_register_current_thread(runtime);
    ysa_gc_safepoint_poll_impl(&SafepointContext::default());
    ysa_gc_exit_managed();

    let epoch = request_safepoint(runtime_ref);
    assert!(super::await_all_threads_parked_by_background(runtime_ref));
    release_safepoint(runtime_ref, epoch);

    ysa_gc_enter_managed();
    ysa_gc_unregister_current_thread(runtime);
    destroy_runtime(runtime);
}

#[test]
fn unsafe_ffi_borrow_excludes_collection() {
    let _guard = match test_lock().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let runtime = create_runtime();
    let runtime_ref = super::runtime_from_handle(runtime);
    ysa_gc_register_current_thread(runtime);
    ysa_gc_safepoint_poll_impl(&SafepointContext::default());
    ysa_gc_exit_managed();
    ysa_gc_begin_unsafe_ffi();

    let attempted = Arc::new(Barrier::new(2));
    let acquired = Arc::new(AtomicBool::new(false));
    let attempted_worker = Arc::clone(&attempted);
    let acquired_worker = Arc::clone(&acquired);
    let runtime_addr = std::ptr::from_ref(runtime_ref) as usize;
    let worker = thread::spawn(move || {
        attempted_worker.wait();
        let runtime = unsafe { &*(runtime_addr as *const super::GcRuntime) };
        let permission = super::acquire_collection_permission(runtime)
            .unwrap_or_else(|| panic!("test collector unexpectedly shut down"));
        acquired_worker.store(true, Ordering::Release);
        drop(permission);
    });

    attempted.wait();
    for _ in 0..32 {
        assert!(!acquired.load(Ordering::Acquire));
        thread::yield_now();
    }
    ysa_gc_end_unsafe_ffi();
    worker
        .join()
        .unwrap_or_else(|_| panic!("FFI exclusion collector thread panicked"));
    assert!(acquired.load(Ordering::Acquire));

    ysa_gc_enter_managed();
    ysa_gc_unregister_current_thread(runtime);
    destroy_runtime(runtime);
}

#[test]
fn active_barrier_shades_the_new_referent() {
    let _guard = match test_lock().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let runtime = create_runtime();
    let runtime_ref = super::runtime_from_handle(runtime);
    ysa_gc_register_current_thread(runtime);
    let owner = ysa_gc_alloc_raw(runtime, 8, 8, None, 1);
    let child = ysa_gc_alloc_raw(runtime, 8, 8, None, 1);
    let outside_child = ysa_gc_alloc_raw(runtime, 8, 8, None, 1);
    let mark_state = Arc::new(super::CollectorMarkState::new(super::with_allocations(
        runtime_ref,
        Clone::clone,
    )));
    super::publish_active_mark(runtime_ref, Arc::clone(&mark_state));

    let mut stack_slot = std::ptr::null_mut::<c_void>();
    super::ysa_gc_write_barrier(std::ptr::from_mut(&mut stack_slot).cast(), outside_child);
    super::ysa_gc_write_barrier(owner, child);
    super::clear_active_mark(runtime_ref);
    let marked = match mark_state.marked.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert_eq!(marked.len(), 1);
    let child_id = mark_state
        .address_index
        .allocation_containing(child as usize)
        .unwrap_or_else(|| panic!("child was not tracked"));
    assert!(marked.contains(&child_id));

    ysa_gc_unregister_current_thread(runtime);
    destroy_runtime(runtime);
}

#[test]
fn realloc_keeps_the_old_allocation_during_a_concurrent_mark() {
    let _guard = match test_lock().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    let runtime = create_runtime();
    let runtime_ref = super::runtime_from_handle(runtime);
    ysa_gc_register_current_thread(runtime);
    assert!(ysa_gc_alloc_raw(runtime, 8, 0, None, 8).is_null());
    assert!(ysa_gc_alloc_raw(runtime, 8, 3, None, 8).is_null());
    let old = ysa_gc_alloc_raw(runtime, 8, 8, None, 8);
    assert!(!old.is_null());
    // SAFETY: the old allocation contains eight writable bytes.
    unsafe { old.cast::<u8>().write_bytes(0x5a, 8) };
    let mark_state = Arc::new(super::CollectorMarkState::new(super::with_allocations(
        runtime_ref,
        Clone::clone,
    )));
    let old_id = mark_state
        .address_index
        .allocation_containing(old as usize)
        .unwrap_or_else(|| panic!("test old allocation is absent from the mark snapshot"));
    super::publish_active_mark(runtime_ref, Arc::clone(&mark_state));

    let new = ysa_gc_realloc_raw(runtime, old, 8, 16, 8, None, 16);
    assert!(!new.is_null());
    assert_ne!(new, old);
    // SAFETY: both allocations remain live until collection, and the new buffer has 16 bytes.
    unsafe {
        assert_eq!(std::slice::from_raw_parts(new.cast::<u8>(), 8), &[0x5a; 8]);
        assert_eq!(std::slice::from_raw_parts(old.cast::<u8>(), 8), &[0x5a; 8]);
    }
    let marked = match mark_state.marked.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert!(marked.contains(&old_id));
    drop(marked);

    let failed = ysa_gc_realloc_raw(runtime, old, 8, usize::MAX, 8, None, 16);
    assert!(failed.is_null());
    assert_eq!(ysa_gc_allocation_count(runtime), 2);
    // SAFETY: a failed reallocation does not modify the old eight-byte allocation.
    unsafe { assert_eq!(std::slice::from_raw_parts(old.cast::<u8>(), 8), &[0x5a; 8]) };
    super::clear_active_mark(runtime_ref);
    ysa_gc_unregister_current_thread(runtime);
    destroy_runtime(runtime);
}

unsafe extern "C" fn trace_three_edges(
    base: *mut c_void,
    count: usize,
    context: *mut c_void,
    visit: TraceVisitFn,
) {
    assert_eq!(count, 1);
    let fields = base.cast::<*mut c_void>();
    for index in 0..3 {
        // SAFETY: randomized graph nodes are allocated as exactly three pointer-aligned fields.
        let child = unsafe { *fields.add(index) };
        visit(context, child);
    }
}

#[test]
fn deterministic_randomized_object_graphs_mark_exactly_the_reachable_nodes() {
    let _guard = match test_lock().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    for initial_seed in [1_u64, 0x5953_4120_4743_0001, u64::MAX - 17] {
        let runtime = create_runtime();
        let mut nodes = Vec::new();
        for _ in 0..48 {
            let node = ysa_gc_alloc_raw(
                runtime,
                3 * std::mem::size_of::<*mut c_void>(),
                std::mem::align_of::<*mut c_void>(),
                Some(trace_three_edges),
                1,
            );
            assert!(!node.is_null());
            nodes.push(node);
        }

        let mut seed = initial_seed;
        let mut edges = vec![[None; 3]; nodes.len()];
        for (node_index, node) in nodes.iter().enumerate() {
            for (edge_index, edge) in edges[node_index].iter_mut().enumerate() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let child = if seed.is_multiple_of(5) {
                    None
                } else {
                    let index = match usize::try_from(seed % 48) {
                        Ok(index) => index,
                        Err(error) => panic!("randomized graph index conversion failed: {error}"),
                    };
                    Some(index)
                };
                *edge = child;
                // SAFETY: every node has storage and alignment for exactly three pointer fields.
                unsafe {
                    *node.cast::<*mut c_void>().add(edge_index) =
                        child.map_or(std::ptr::null_mut(), |index| nodes[index]);
                }
            }
        }

        let roots = [0, 7, 19];
        let mut expected = vec![false; nodes.len()];
        let mut pending = roots.to_vec();
        while let Some(index) = pending.pop() {
            if expected[index] {
                continue;
            }
            expected[index] = true;
            pending.extend(edges[index].iter().flatten().copied());
        }

        let mark_state = super::CollectorMarkState::new(super::with_allocations(
            super::runtime_from_handle(runtime),
            Clone::clone,
        ));
        for root in roots {
            super::mark_edge(&mark_state, nodes[root] as usize);
        }
        super::trace_marked_allocations(&mark_state);
        let marked = match mark_state.marked.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let marked_bases = marked
            .iter()
            .filter_map(|id| mark_state.allocations.get(id).map(|record| record.base))
            .collect::<std::collections::HashSet<_>>();
        for (index, node) in nodes.iter().enumerate() {
            assert_eq!(
                marked_bases.contains(&(*node as usize)),
                expected[index],
                "seed {initial_seed} node {index}"
            );
        }
        drop(marked);
        destroy_runtime(runtime);
    }
}

#[test]
fn registration_during_collection_waits_for_managed_entry() {
    let runtime = Arc::new(super::GcRuntime::default());
    let epoch = request_safepoint(&runtime);
    let (registered, registered_rx) = std::sync::mpsc::channel();
    let (entered, entered_rx) = std::sync::mpsc::channel();
    let worker_runtime = Arc::clone(&runtime);
    let worker = thread::spawn(move || {
        let handle = Arc::as_ptr(&worker_runtime).cast_mut().cast();
        super::ffi::register_thread(handle);
        registered
            .send(())
            .unwrap_or_else(|error| panic!("registration signal failed: {error}"));
        ysa_gc_enter_managed();
        entered
            .send(())
            .unwrap_or_else(|error| panic!("entry signal failed: {error}"));
        ysa_gc_unregister_current_thread(handle);
    });
    registered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap_or_else(|error| panic!("registration must finish during collection: {error}"));
    {
        let state = runtime
            .safepoint
            .lock()
            .unwrap_or_else(|_| panic!("test state poisoned"));
        assert_eq!(state.threads.len(), 1);
        assert!(
            state
                .threads
                .values()
                .all(|record| record.parked && record.exited)
        );
        assert!(
            entered_rx.try_recv().is_err(),
            "new thread entered managed code during collection"
        );
    }
    assert!(super::await_all_threads_parked_by_background(&runtime));
    release_safepoint(&runtime, epoch);
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap_or_else(|error| panic!("managed entry must resume after collection: {error}"));
    worker
        .join()
        .unwrap_or_else(|_| panic!("registration worker panicked"));
    assert_eq!(registered_thread_count(&runtime), 0);
}

#[test]
fn unregistering_a_running_thread_releases_a_collection_waiter() {
    let runtime = Arc::new(super::GcRuntime::default());
    let handle = Arc::as_ptr(&runtime).cast_mut().cast();
    ysa_gc_register_current_thread(handle);
    let epoch = request_safepoint(&runtime);
    let worker_runtime = Arc::clone(&runtime);
    let (started, started_rx) = std::sync::mpsc::channel();
    let (finished, finished_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        started
            .send(())
            .unwrap_or_else(|error| panic!("collector signal failed: {error}"));
        let complete = super::await_all_threads_parked_by_background(&worker_runtime);
        finished
            .send(complete)
            .unwrap_or_else(|error| panic!("collection signal failed: {error}"));
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap_or_else(|error| panic!("collector must start: {error}"));
    ysa_gc_unregister_current_thread(handle);
    assert_eq!(
        finished_rx.recv_timeout(std::time::Duration::from_secs(5)),
        Ok(true)
    );
    release_safepoint(&runtime, epoch);
    worker
        .join()
        .unwrap_or_else(|_| panic!("collection waiter panicked"));
}
