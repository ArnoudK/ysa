//! Audited native platform shims whose C shapes cannot yet be expressed directly in YSA.

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, ptr, slice};

/// Copies one environment value into caller-owned storage.
///
/// Returns `0` when found, `1` when missing, `2` when the output is too small,
/// and `-1` for an invalid boundary argument. `required` receives the exact
/// byte length for found values, including empty values.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ysa_linux_environment_get(
    name: *const u8,
    name_len: usize,
    output: *mut u8,
    output_len: usize,
    required: *mut usize,
) -> i32 {
    if required.is_null() || (name.is_null() && name_len != 0) {
        return -1;
    }

    // SAFETY: the caller promises `name` addresses `name_len` readable bytes.
    let name = unsafe { slice::from_raw_parts(name, name_len) };
    if name.contains(&0) || name.contains(&b'=') {
        return -1;
    }
    let Some(value) = std::env::var_os(OsStr::from_bytes(name)) else {
        // SAFETY: `required` was validated non-null above.
        unsafe { required.write(0) };
        return 1;
    };
    let value = value.as_os_str().as_bytes();
    // SAFETY: `required` was validated non-null above.
    unsafe { required.write(value.len()) };
    if output.is_null() {
        return 2;
    }
    if output_len < value.len() {
        return 2;
    }
    if !value.is_empty() {
        // SAFETY: the caller promises `output` addresses `output_len` writable
        // bytes, and the capacity check above proves the copy fits.
        unsafe { ptr::copy_nonoverlapping(value.as_ptr(), output, value.len()) };
    }
    0
}

#[cfg(test)]
mod tests {
    use super::ysa_linux_environment_get;

    #[test]
    fn environment_get_queries_then_copies() {
        let name = b"PATH";
        let mut required = 0_usize;
        // SAFETY: all pointers refer to live objects for the stated lengths.
        let query = unsafe {
            ysa_linux_environment_get(
                name.as_ptr(),
                name.len(),
                std::ptr::null_mut(),
                0,
                &raw mut required,
            )
        };
        assert_eq!(query, 2);
        assert!(required > 0);
        let mut output = vec![0_u8; required];
        // SAFETY: `output` has exactly the queried writable capacity.
        let copy = unsafe {
            ysa_linux_environment_get(
                name.as_ptr(),
                name.len(),
                output.as_mut_ptr(),
                output.len(),
                &raw mut required,
            )
        };
        assert_eq!(copy, 0);
        assert!(!output.is_empty());
    }
}
