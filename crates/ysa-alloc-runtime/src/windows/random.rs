//! Operating-system cryptographic random bytes.

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_random(out: *mut u8, length: usize) -> i64 {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    if length == 0 {
        return 0;
    }
    if out.is_null() || length > isize::MAX as usize {
        return -22;
    }
    let count = u32::try_from(length).unwrap_or(u32::MAX);
    // SAFETY: the caller supplies count writable bytes. The system RNG flag
    // selects the provider and permits a null algorithm handle.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            out,
            count,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 { -5 } else { i64::from(count) }
}
