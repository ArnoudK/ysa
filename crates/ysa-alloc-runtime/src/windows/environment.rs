//! Windows environment services.

use super::{Mutex, lock, number, status, text};

fn environment_lock() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}
fn name(pointer: *const u8, length: usize) -> Result<String, i32> {
    let name = text(pointer, length)?;
    if name.is_empty() || name.contains('=') {
        return Err(-22);
    }
    Ok(name)
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_env_get(
    pointer: *const u8,
    length: usize,
    output: *mut *mut u8,
    size: *mut usize,
) -> i32 {
    number((|| {
        if output.is_null() || size.is_null() {
            return Err(-22);
        }
        let name = name(pointer, length)?;
        let _guard = lock(environment_lock());
        let Some(value) = std::env::var_os(name) else {
            return Ok(1);
        };
        let mut bytes = value
            .into_string()
            .map_err(|_| -22)?
            .into_bytes()
            .into_boxed_slice();
        // SAFETY: both output pointers are writable. Ownership transfers to bytes_free.
        unsafe {
            size.write(bytes.len());
            output.write(bytes.as_mut_ptr());
        }
        let _ = Box::into_raw(bytes);
        Ok(0)
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_bytes_free(pointer: *mut u8, length: usize) {
    // SAFETY: the caller returns exactly the allocation received from env_get, once.
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            pointer, length,
        )));
    }
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_env_set(
    pointer: *const u8,
    length: usize,
    value: *const u8,
    size: usize,
    overwrite: i32,
) -> i32 {
    status((|| {
        let name = name(pointer, length)?;
        let value = text(value, size)?;
        let _guard = lock(environment_lock());
        if overwrite != 0 || std::env::var_os(&name).is_none() {
            // SAFETY: Windows environment mutation is thread-safe; names and values were validated.
            unsafe {
                std::env::set_var(name, value);
            }
        }
        Ok(())
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_env_unset(pointer: *const u8, length: usize) -> i32 {
    status((|| {
        let name = name(pointer, length)?;
        let _guard = lock(environment_lock());
        // SAFETY: Windows environment mutation is thread-safe and the name was validated.
        unsafe {
            std::env::remove_var(name);
        }
        Ok(())
    })())
}
