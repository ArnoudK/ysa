//! Audited native boundary for the Windows standard-library backends.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicI32, Ordering},
    },
};

mod environment;
mod file;
mod net;
mod process;
mod random;
mod thread;
mod time;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|_| panic!("Windows runtime registry was poisoned"))
}

struct Handles<T> {
    entries: Mutex<HashMap<i32, Arc<Mutex<T>>>>,
}

impl<T> Handles<T> {
    fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }
    fn insert(&self, value: T) -> Result<i32, i32> {
        let id = next_descriptor()?;
        lock(&self.entries).insert(id, Arc::new(Mutex::new(value)));
        Ok(id)
    }
    fn get(&self, id: i32) -> Result<Arc<Mutex<T>>, i32> {
        lock(&self.entries).get(&id).map(Arc::clone).ok_or(-9)
    }
    fn duplicate(&self, id: i32) -> Result<i32, i32> {
        let resource = self.get(id)?;
        let copy = next_descriptor()?;
        lock(&self.entries).insert(copy, resource);
        Ok(copy)
    }
    fn remove(&self, id: i32) -> Result<Arc<Mutex<T>>, i32> {
        lock(&self.entries).remove(&id).ok_or(-9)
    }
}

fn error(error: std::io::Error) -> i32 {
    use std::io::ErrorKind;
    let kind = error.kind();
    drop(error);
    -match kind {
        ErrorKind::NotFound => 2,
        ErrorKind::PermissionDenied => 13,
        ErrorKind::AlreadyExists => 17,
        ErrorKind::NotADirectory => 20,
        ErrorKind::IsADirectory => 21,
        ErrorKind::StorageFull => 28,
        ErrorKind::ReadOnlyFilesystem => 30,
        ErrorKind::DirectoryNotEmpty => 39,
        ErrorKind::Interrupted => 4,
        ErrorKind::WouldBlock => 11,
        ErrorKind::OutOfMemory => 12,
        ErrorKind::InvalidInput | ErrorKind::InvalidData => 22,
        ErrorKind::BrokenPipe => 32,
        ErrorKind::Unsupported => 95,
        ErrorKind::AddrInUse => 98,
        ErrorKind::ConnectionReset => 104,
        ErrorKind::TimedOut => 110,
        ErrorKind::ConnectionRefused => 111,
        _ => 5,
    }
}

fn text(pointer: *const u8, length: usize) -> Result<String, i32> {
    if length == 0 {
        return Ok(String::new());
    }
    if pointer.is_null() || length > isize::MAX as usize {
        return Err(-22);
    }
    // SAFETY: YSA supplies a readable slice for this synchronous FFI call.
    let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
    if bytes.contains(&0) {
        return Err(-22);
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| -22)
}

fn status(result: Result<(), i32>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(code) => code,
    }
}
fn number(result: Result<i32, i32>) -> i32 {
    match result {
        Ok(value) | Err(value) => value,
    }
}

fn next_descriptor() -> Result<i32, i32> {
    static NEXT: AtomicI32 = AtomicI32::new(3);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
        next.checked_add(1)
    })
    .map_err(|_| -12)
}

#[cfg(test)]
mod tests {
    #[test]
    fn filesystem_errors_keep_the_shared_status_codes() {
        use std::io::{Error, ErrorKind};
        for (kind, code) in [
            (ErrorKind::NotFound, -2),
            (ErrorKind::PermissionDenied, -13),
            (ErrorKind::AlreadyExists, -17),
            (ErrorKind::NotADirectory, -20),
            (ErrorKind::IsADirectory, -21),
            (ErrorKind::StorageFull, -28),
            (ErrorKind::ReadOnlyFilesystem, -30),
            (ErrorKind::DirectoryNotEmpty, -39),
        ] {
            assert_eq!(super::error(Error::from(kind)), code);
        }
    }
}
