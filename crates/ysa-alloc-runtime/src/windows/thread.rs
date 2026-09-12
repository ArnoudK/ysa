//! Windows thread services.

use super::{HashMap, Mutex, OnceLock, error, lock, status};
use std::ffi::c_void;

type Worker = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
fn workers() -> &'static Mutex<HashMap<u64, std::thread::JoinHandle<usize>>> {
    static WORKERS: OnceLock<Mutex<HashMap<u64, std::thread::JoinHandle<usize>>>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(HashMap::new()))
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_thread_create(
    out: *mut u64,
    attributes: *const c_void,
    entry: Option<Worker>,
    argument: *mut c_void,
) -> i32 {
    let result = (|| {
        let Some(entry) = entry else {
            return Err(-22);
        };
        if out.is_null() || !attributes.is_null() {
            return Err(-22);
        }
        let id = u64::try_from(super::next_descriptor()?).map_err(|_| -22)?;
        let argument = argument.addr();
        let thread = std::thread::Builder::new()
            .spawn(move || {
                // SAFETY: the validated retained callback and userdata remain live until join.
                unsafe { entry(std::ptr::with_exposed_provenance_mut(argument)).addr() }
            })
            .map_err(error)?;
        lock(workers()).insert(id, thread);
        // SAFETY: std.io provides writable thread handle storage.
        unsafe {
            out.write(id);
        }
        Ok(())
    })();
    // Worker APIs return positive status codes, matching std.io's thread contract.
    -status(result)
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_thread_join(id: u64, output: *mut *mut c_void) -> i32 {
    -status((|| {
        let thread = {
            let mut workers = lock(workers());
            let thread = workers.get(&id).ok_or(-22)?;
            if thread.thread().id() == std::thread::current().id() {
                return Err(-35);
            }
            workers.remove(&id).ok_or(-22)?
        };
        let result = thread
            .join()
            .unwrap_or_else(|_| panic!("Windows worker panicked"));
        if !output.is_null() {
            // SAFETY: optional output storage belongs to the caller and is valid when non-null.
            unsafe {
                output.write(std::ptr::with_exposed_provenance_mut(result));
            }
        }
        Ok(())
    })())
}
