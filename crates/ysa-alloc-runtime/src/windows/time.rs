//! Windows time services.

use super::{error, status};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        Threading::{GetCurrentProcess, GetCurrentThread, GetProcessTimes, GetThreadTimes},
        WindowsProgramming::{QueryInterruptTimePrecise, QueryUnbiasedInterruptTimePrecise},
    },
};

#[repr(C)]
struct Timespec {
    seconds: i64,
    nanoseconds: i64,
}
fn clock(clock: i32) -> Result<u64, i32> {
    match clock {
        0 => u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| -22)?
                .as_nanos(),
        )
        .map_err(|_| -22),
        1 | 7 => {
            let mut ticks = 0;
            // SAFETY: these APIs write a single counter to the supplied live local.
            unsafe {
                if clock == 1 {
                    QueryUnbiasedInterruptTimePrecise(&raw mut ticks);
                } else {
                    QueryInterruptTimePrecise(&raw mut ticks);
                }
            }
            ticks.checked_mul(100).ok_or(-22)
        }
        2 | 3 => {
            let mut creation = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            // SAFETY: pseudo-handles are valid for this process/thread, and output storage is live.
            let result = unsafe {
                if clock == 2 {
                    GetProcessTimes(
                        GetCurrentProcess(),
                        &raw mut creation,
                        &raw mut exit,
                        &raw mut kernel,
                        &raw mut user,
                    )
                } else {
                    GetThreadTimes(
                        GetCurrentThread(),
                        &raw mut creation,
                        &raw mut exit,
                        &raw mut kernel,
                        &raw mut user,
                    )
                }
            };
            if result == 0 {
                return Err(error(std::io::Error::last_os_error()));
            }
            let ticks = |time: FILETIME| {
                (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
            };
            ticks(kernel)
                .checked_add(ticks(user))
                .and_then(|ticks| ticks.checked_mul(100))
                .ok_or(-22)
        }
        _ => Err(-22),
    }
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_clock(clock_id: i32, out: *mut Timespec) -> i32 {
    status((|| {
        if out.is_null() {
            return Err(-22);
        }
        let now = clock(clock_id)?;
        // SAFETY: std.time supplies writable Timespec storage.
        unsafe {
            out.write(Timespec {
                seconds: i64::try_from(now / 1_000_000_000).map_err(|_| -22)?,
                nanoseconds: i64::try_from(now % 1_000_000_000).map_err(|_| -22)?,
            });
        }
        Ok(())
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_sleep(clock_id: i32, seconds: i64, nanoseconds: i64) -> i32 {
    status((|| {
        if !matches!(clock_id, 0 | 1 | 7) || !(0..1_000_000_000).contains(&nanoseconds) {
            return Err(-22);
        }
        let deadline = u64::try_from(seconds)
            .map_err(|_| -22)?
            .checked_mul(1_000_000_000)
            .and_then(|value| value.checked_add(nanoseconds.cast_unsigned()))
            .ok_or(-22)?;
        loop {
            let now = clock(clock_id)?;
            if now >= deadline {
                return Ok(());
            }
            std::thread::sleep(Duration::from_nanos((deadline - now).min(50_000_000)));
        }
    })())
}
