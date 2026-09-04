use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{
    Arc, Barrier, Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::thread;

use super::{
    SafepointContext, StackMapLocationKind, align_up, await_all_threads_parked,
    current_safepoint_epoch, parse_stack_map_section, registered_thread_count, release_safepoint,
    request_safepoint, ysa_gc_alloc_raw, ysa_gc_allocation_count, ysa_gc_begin_unsafe_ffi,
    ysa_gc_end_unsafe_ffi, ysa_gc_enter_managed, ysa_gc_exit_managed, ysa_gc_mark_edge,
    ysa_gc_register_current_thread, ysa_gc_registered_alignment_sum, ysa_gc_runtime_create,
    ysa_gc_runtime_destroy, ysa_gc_safepoint_poll_impl, ysa_gc_stackmap_function_count,
    ysa_gc_stackmap_record_count, ysa_gc_total_allocation_bytes, ysa_gc_unregister_current_thread,
};

fn test_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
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
        thread
            .join()
            .unwrap_or_else(|_| panic!("allocation worker thread panicked"));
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
        super::current_thread_id()
            .unwrap_or_else(|| panic!("test collector thread must be registered")),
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
        super::current_thread_id()
            .unwrap_or_else(|| panic!("test collector thread must be registered")),
        SafepointContext::default(),
    );
    release_safepoint(runtime_ref, epoch);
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
    let child = ysa_gc_alloc_raw(runtime, 8, 8, None, 1);
    let mark_state = Arc::new(super::CollectorMarkState::new(super::with_allocations(
        runtime_ref,
        Clone::clone,
    )));
    super::publish_active_mark(runtime_ref, Arc::clone(&mark_state));

    super::shade_active_edge(runtime_ref, child as usize);
    super::clear_active_mark(runtime_ref);
    let marked = match mark_state.marked.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert_eq!(marked.len(), 1);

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
    bytes.resize(
        align_up(bytes.len(), 8)
            .unwrap_or_else(|error| panic!("test stack-map alignment failed: {error}")),
        0,
    );
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&9u16.to_le_bytes());
    bytes.push(0);
    bytes.push(8);
    bytes.resize(
        align_up(bytes.len(), 8)
            .unwrap_or_else(|error| panic!("test stack-map alignment failed: {error}")),
        0,
    );

    let section = parse_stack_map_section(&bytes, 0)
        .unwrap_or_else(|error| panic!("test stack map must parse: {error}"))
        .unwrap_or_else(|| panic!("non-empty test stack map must produce a section"));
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

unsafe extern "C" fn trace_three_edges(base: *mut c_void, count: usize, context: *mut c_void) {
    assert_eq!(count, 1);
    let fields = base.cast::<*mut c_void>();
    for index in 0..3 {
        // SAFETY: randomized graph nodes are allocated as exactly three pointer-aligned fields.
        let child = unsafe { *fields.add(index) };
        ysa_gc_mark_edge(context, child);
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

    let mark_state = super::CollectorMarkState::new(super::with_allocations(
        super::runtime_from_handle(runtime),
        Clone::clone,
    ));
    super::mark_edge(&mark_state, parent as usize);
    super::trace_marked_allocations(&mark_state);

    let marked = match mark_state.marked.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    assert_eq!(marked.len(), 2);
    destroy_runtime(runtime);
}
