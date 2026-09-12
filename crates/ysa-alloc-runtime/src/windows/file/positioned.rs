//! Offset-based file I/O must not move the sequential file cursor.

use super::{Resource, error, handles, lock, status};
use std::{
    fs::File,
    os::windows::io::{AsRawHandle, FromRawHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_IO_PENDING, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_WRITE_DATA, ReOpenFile, ReadFile, WriteFile,
    },
    System::IO::{GetOverlappedResult, OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0},
};

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_file_resize(fd: i32, length: u64) -> i32 {
    status((|| {
        if length > i64::MAX as u64 {
            return Err(-22);
        }
        let resource = handles().get(fd)?;
        match &*lock(&resource) {
            Resource::File(file) => file.file.set_len(length).map_err(error),
            Resource::Directory { .. } => Err(-21),
        }
    })())
}

fn transfer(
    fd: i32,
    pointer: *mut u8,
    length: usize,
    offset: u64,
    writing: bool,
) -> Result<u32, i32> {
    if offset > i64::MAX as u64
        || length > isize::MAX as usize
        || (length != 0 && pointer.is_null())
    {
        return Err(-22);
    }
    let resource = handles().get(fd)?;
    let resource = lock(&resource);
    let Resource::File(source) = &*resource else {
        return Err(-21);
    };
    if writing && source.append {
        return Err(-22);
    }
    if (writing && !source.writable) || (!writing && !source.readable) {
        return Err(-9);
    }
    let access = if writing {
        FILE_WRITE_DATA
    } else {
        FILE_READ_DATA
    };
    // SAFETY: source retains a live handle. ReOpenFile resolves the same file
    // object, including after a rename, with an independent overlapped cursor.
    let raw = unsafe {
        ReOpenFile(
            source.file.as_raw_handle(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_FLAG_OVERLAPPED,
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(error(std::io::Error::last_os_error()));
    }
    // SAFETY: a successful ReOpenFile transfers exclusive ownership.
    let file = unsafe { File::from_raw_handle(raw) };
    drop(resource);
    let length = u32::try_from(length).unwrap_or(u32::MAX);
    let mut overlapped = OVERLAPPED {
        Anonymous: OVERLAPPED_0 {
            Anonymous: OVERLAPPED_0_0 {
                Offset: u32::try_from(offset & u64::from(u32::MAX)).map_err(|_| -22)?,
                OffsetHigh: (offset >> 32) as u32,
            },
        },
        ..Default::default()
    };
    let mut count = 0;
    // SAFETY: the caller provides length bytes, and the operation finishes
    // before its buffer, OVERLAPPED storage, or owning file can be released.
    let started = unsafe {
        if writing {
            WriteFile(
                file.as_raw_handle(),
                pointer.cast_const(),
                length,
                &raw mut count,
                &raw mut overlapped,
            )
        } else {
            ReadFile(
                file.as_raw_handle(),
                pointer,
                length,
                &raw mut count,
                &raw mut overlapped,
            )
        }
    };
    if started == 0 {
        let err = std::io::Error::last_os_error();
        if !writing && err.raw_os_error() == Some(ERROR_HANDLE_EOF.cast_signed()) {
            return Ok(0);
        }
        if err.raw_os_error() != Some(ERROR_IO_PENDING.cast_signed()) {
            return Err(error(err));
        }
        // SAFETY: this handle has one outstanding operation. Waiting keeps all
        // storage live until completion, without changing the original cursor.
        if unsafe {
            GetOverlappedResult(
                file.as_raw_handle(),
                &raw const overlapped,
                &raw mut count,
                1,
            )
        } == 0
        {
            let err = std::io::Error::last_os_error();
            if !writing && err.raw_os_error() == Some(ERROR_HANDLE_EOF.cast_signed()) {
                return Ok(0);
            }
            return Err(error(err));
        }
    }
    Ok(count)
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_file_read_at(fd: i32, out: *mut u8, length: usize, offset: u64) -> i64 {
    match transfer(fd, out, length, offset, false) {
        Ok(count) => i64::from(count),
        Err(code) => i64::from(code),
    }
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_file_write_at(
    fd: i32,
    bytes: *const u8,
    length: usize,
    offset: u64,
) -> i64 {
    match transfer(fd, bytes.cast_mut(), length, offset, true) {
        Ok(count) => i64::from(count),
        Err(code) => i64::from(code),
    }
}
