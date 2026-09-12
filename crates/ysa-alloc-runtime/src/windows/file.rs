//! Windows file descriptors and directory iteration for std.file.

use super::{Handles, OnceLock, error, lock, number, status, text};
use std::{
    ffi::OsString,
    fs::{File, OpenOptions, ReadDir},
    io::{Read, Seek, SeekFrom, Write},
    iter::Peekable,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::PathBuf,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    GetFinalPathNameByHandleW,
};

mod positioned;

struct OpenFile {
    file: File,
    readable: bool,
    writable: bool,
    append: bool,
}

enum Resource {
    File(OpenFile),
    Directory {
        file: File,
        entries: Option<Box<Peekable<ReadDir>>>,
    },
}
fn handles() -> &'static Handles<Resource> {
    static HANDLES: OnceLock<Handles<Resource>> = OnceLock::new();
    HANDLES.get_or_init(Handles::new)
}
fn path(directory: i32, pointer: *const u8, length: usize) -> Result<PathBuf, i32> {
    let path = PathBuf::from(text(pointer, length)?);
    if path.is_absolute() || directory == -100 {
        return Ok(path);
    }
    let resource = handles().get(directory)?;
    match &*lock(&resource) {
        Resource::Directory { file, .. } => Ok(directory_path(file)?.join(path)),
        Resource::File(_) => Err(-20),
    }
}

fn directory_path(file: &File) -> Result<PathBuf, i32> {
    let mut buffer = vec![0u16; 260];
    loop {
        // SAFETY: file owns a live directory handle and buffer is writable UTF-16 storage.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                u32::try_from(buffer.len()).map_err(|_| -22)?,
                0,
            )
        } as usize;
        if length == 0 {
            return Err(error(std::io::Error::last_os_error()));
        }
        if length < buffer.len() {
            let path = PathBuf::from(OsString::from_wide(&buffer[..length]));
            let current = open_directory(&path)?;
            // Wine can retain the opened name after a rename. Never follow that name
            // into a replacement directory with a different identity.
            if file_identity(file)? != file_identity(&current)? {
                return Err(-95);
            }
            return Ok(path);
        }
        buffer.resize(length, 0);
    }
}

fn open_directory(path: &std::path::Path) -> Result<File, i32> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(error)?;
    if !file.metadata().map_err(error)?.is_dir() {
        return Err(-20);
    }
    Ok(file)
}

fn file_identity(file: &File) -> Result<(u32, u32, u32), i32> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns a live handle and info is writable native metadata storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
        return Err(error(std::io::Error::last_os_error()));
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_openat(
    directory: i32,
    name: *const u8,
    length: usize,
    flags: i32,
    _mode: i32,
) -> i32 {
    number((|| {
        if flags & !(3 | 64 | 128 | 512 | 1024 | 65536) != 0 || flags & 3 == 3 {
            return Err(-22);
        }
        let path = path(directory, name, length)?;
        if flags & 65536 != 0 {
            if flags & !65536 != 0 {
                return Err(-22);
            }
            return handles().insert(Resource::Directory {
                file: open_directory(&path)?,
                entries: None,
            });
        }
        let file = OpenOptions::new()
            .read(flags & 3 != 1)
            .write(flags & 3 != 0)
            .create(flags & 64 != 0)
            .create_new(flags & 0xc0 == 0xc0)
            .truncate(flags & 512 != 0)
            .append(flags & 1024 != 0)
            .open(path)
            .map_err(error)?;
        handles().insert(Resource::File(OpenFile {
            file,
            readable: flags & 3 != 1,
            writable: flags & 3 != 0,
            append: flags & 1024 != 0,
        }))
    })())
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_read(fd: i32, pointer: *mut u8, length: usize) -> i64 {
    let result = (|| {
        if length == 0 {
            return Ok(0);
        }
        if pointer.is_null() || length > isize::MAX as usize {
            return Err(-22);
        }
        // SAFETY: std.file passes writable storage of length bytes.
        let buffer = unsafe { std::slice::from_raw_parts_mut(pointer, length) };
        if fd == 0 {
            return standard_read(buffer);
        }
        let resource = handles().get(fd)?;
        match &mut *lock(&resource) {
            Resource::File(file) => file.file.read(buffer).map_err(error),
            Resource::Directory { .. } => Err(-21),
        }
    })();
    match result {
        Ok(count) => i64::try_from(count).unwrap_or_else(|_| panic!("file count exceeds i64")),
        Err(code) => i64::from(code),
    }
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_write(fd: i32, pointer: *const u8, length: usize) -> i64 {
    let result = (|| {
        if length == 0 {
            return Ok(0);
        }
        if pointer.is_null() || length > isize::MAX as usize {
            return Err(-22);
        }
        // SAFETY: std.file passes readable storage of length bytes.
        let buffer = unsafe { std::slice::from_raw_parts(pointer, length) };
        if fd == 1 {
            return standard_write(1, buffer);
        }
        if fd == 2 {
            return standard_write(2, buffer);
        }
        let resource = handles().get(fd)?;
        match &mut *lock(&resource) {
            Resource::File(file) => file.file.write(buffer).map_err(error),
            Resource::Directory { .. } => Err(-21),
        }
    })();
    match result {
        Ok(count) => i64::try_from(count).unwrap_or_else(|_| panic!("file count exceeds i64")),
        Err(code) => i64::from(code),
    }
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_close(fd: i32) -> i32 {
    status(handles().remove(fd).map(|_| ()))
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_fsync(fd: i32) -> i32 {
    status((|| {
        let resource = handles().get(fd)?;
        match &*lock(&resource) {
            Resource::File(file) => file.file.sync_all().map_err(error),
            Resource::Directory { .. } => Err(-22),
        }
    })())
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_lseek(fd: i32, offset: i64, whence: i32) -> i64 {
    let result = (|| {
        let position = match whence {
            0 => SeekFrom::Start(u64::try_from(offset).map_err(|_| -22)?),
            1 => SeekFrom::Current(offset),
            2 => SeekFrom::End(offset),
            _ => return Err(-22),
        };
        let resource = handles().get(fd)?;
        match &mut *lock(&resource) {
            Resource::File(file) => file.file.seek(position).map_err(error),
            Resource::Directory { .. } => Err(-22),
        }
    })();
    match result {
        Ok(position) => i64::try_from(position).unwrap_or(-22),
        Err(code) => i64::from(code),
    }
}

#[repr(C)]
struct Stat {
    size: i64,
    mode: u32,
}
fn write_stat(metadata: &std::fs::Metadata, out: *mut Stat) -> Result<(), i32> {
    if out.is_null() {
        return Err(-22);
    }
    let size = i64::try_from(metadata.len()).map_err(|_| -22)?;
    let mode = if metadata.is_dir() {
        16384
    } else if metadata.is_symlink() {
        40960
    } else {
        32768
    };
    // SAFETY: the caller supplies writable Stat storage.
    unsafe {
        out.write(Stat { size, mode });
    }
    Ok(())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_fstat(fd: i32, out: *mut Stat) -> i32 {
    status((|| {
        let resource = handles().get(fd)?;
        let metadata = match &*lock(&resource) {
            Resource::File(file) => file.file.metadata(),
            Resource::Directory { file, .. } => file.metadata(),
        }
        .map_err(error)?;
        write_stat(&metadata, out)
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_fstatat(
    fd: i32,
    name: *const u8,
    length: usize,
    out: *mut Stat,
    flags: i32,
) -> i32 {
    status((|| {
        let path = path(fd, name, length)?;
        let metadata = match flags {
            0 => std::fs::metadata(path),
            256 => std::fs::symlink_metadata(path),
            _ => return Err(-22),
        }
        .map_err(error)?;
        write_stat(&metadata, out)
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_mkdirat(fd: i32, name: *const u8, length: usize, _mode: i32) -> i32 {
    status(path(fd, name, length).and_then(|path| std::fs::create_dir(path).map_err(error)))
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_unlinkat(fd: i32, name: *const u8, length: usize, flags: i32) -> i32 {
    status(path(fd, name, length).and_then(|path| match flags {
        0 => std::fs::remove_file(path).map_err(error),
        512 => std::fs::remove_dir(path).map_err(error),
        _ => Err(-22),
    }))
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_renameat(
    old_fd: i32,
    old: *const u8,
    old_length: usize,
    new_fd: i32,
    new: *const u8,
    new_length: usize,
) -> i32 {
    status((|| {
        std::fs::rename(
            path(old_fd, old, old_length)?,
            path(new_fd, new, new_length)?,
        )
        .map_err(error)
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_getdents64(fd: i32, pointer: *mut u8, length: usize) -> i64 {
    match directory_entries(fd, pointer, length) {
        Ok(count) => i64::try_from(count).unwrap_or_else(|_| panic!("file count exceeds i64")),
        Err(code) => i64::from(code),
    }
}
fn directory_entries(fd: i32, pointer: *mut u8, length: usize) -> Result<usize, i32> {
    if pointer.is_null() || length > isize::MAX as usize {
        return Err(-22);
    }
    let resource = handles().get(fd)?;
    let mut resource = lock(&resource);
    let Resource::Directory { file, entries } = &mut *resource else {
        return Err(-22);
    };
    if entries.is_none() {
        *entries = Some(Box::new(
            std::fs::read_dir(directory_path(file)?)
                .map_err(error)?
                .peekable(),
        ));
    }
    let entries = entries.as_mut().ok_or(-5)?;
    // SAFETY: the directory iterator passes writable storage of length bytes.
    let buffer = unsafe { std::slice::from_raw_parts_mut(pointer, length) };
    let mut cursor = 0;
    while let Some(entry) = entries.peek() {
        let entry = entry
            .as_ref()
            .map_err(|err| error(std::io::Error::new(err.kind(), err.to_string())))?;
        let name = entry.file_name().into_string().map_err(|_| -22)?;
        let size = (20 + name.len() + 7) & !7;
        if size > length - cursor {
            if cursor == 0 {
                return Err(-22);
            }
            break;
        }
        let kind = entry.file_type().map_err(error)?;
        let record = &mut buffer[cursor..cursor + size];
        record.fill(0);
        record[16..18].copy_from_slice(&u16::try_from(size).map_err(|_| -22)?.to_le_bytes());
        record[18] = if kind.is_dir() {
            4
        } else if kind.is_symlink() {
            10
        } else {
            8
        };
        record[19..19 + name.len()].copy_from_slice(name.as_bytes());
        cursor += size;
        entries.next();
    }
    Ok(cursor)
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_pipe(out: *mut i32) -> i32 {
    status((|| {
        if out.is_null() {
            return Err(-22);
        }
        let mut reader = std::ptr::null_mut();
        let mut writer = std::ptr::null_mut();
        // SAFETY: both outputs are writable handles. Null security attributes
        // create non-inheritable handles; each successful handle is owned by File.
        unsafe {
            if windows_sys::Win32::System::Pipes::CreatePipe(
                &raw mut reader,
                &raw mut writer,
                std::ptr::null(),
                0,
            ) == 0
            {
                return Err(error(std::io::Error::last_os_error()));
            }
            let reader = File::from_raw_handle(reader);
            let writer = File::from_raw_handle(writer);
            let read_fd = handles().insert(Resource::File(OpenFile {
                file: reader,
                readable: true,
                writable: false,
                append: false,
            }))?;
            let write_fd = match handles().insert(Resource::File(OpenFile {
                file: writer,
                readable: false,
                writable: true,
                append: false,
            })) {
                Ok(fd) => fd,
                Err(code) => {
                    handles().remove(read_fd)?;
                    return Err(code);
                }
            };
            // The platform caller provides two consecutive i32 outputs.
            out.write(read_fd);
            out.add(1).write(write_fd);
        }
        Ok(())
    })())
}

pub(super) fn child_stdio(fd: i32) -> Result<std::process::Stdio, i32> {
    if (0..=2).contains(&fd) {
        let handle = standard_handle(fd)?.try_clone_to_owned().map_err(error)?;
        return Ok(std::process::Stdio::from(handle));
    }
    let resource = handles().get(fd)?;
    match &*lock(&resource) {
        Resource::File(file) => Ok(std::process::Stdio::from(
            file.file.try_clone().map_err(error)?,
        )),
        Resource::Directory { .. } => Err(-21),
    }
}

fn standard_handle(fd: i32) -> Result<std::os::windows::io::BorrowedHandle<'static>, i32> {
    // SAFETY: GetStdHandle returns a borrowed process handle. Runtime code does
    // not close or replace standard handles; ownership never transfers here.
    let raw =
        unsafe { windows_sys::Win32::System::Console::GetStdHandle((-10i32 - fd).cast_unsigned()) };
    if raw.is_null() || raw == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(-9);
    }
    // SAFETY: standard handles stay owned by the process.
    Ok(unsafe { std::os::windows::io::BorrowedHandle::borrow_raw(raw) })
}

fn standard_read(buffer: &mut [u8]) -> Result<usize, i32> {
    let handle = standard_handle(0)?;
    let mut count = 0;
    let length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    // SAFETY: handle is live, buffer has length writable bytes, and this is
    // synchronous I/O. Use raw bytes without Rust console decoding or buffering.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::ReadFile(
            handle.as_raw_handle(),
            buffer.as_mut_ptr(),
            length,
            &raw mut count,
            std::ptr::null_mut(),
        )
    } == 0
    {
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::BrokenPipe {
            return Ok(0);
        }
        return Err(error(err));
    }
    Ok(count as usize)
}

fn standard_write(fd: i32, buffer: &[u8]) -> Result<usize, i32> {
    let handle = standard_handle(fd)?;
    let mut count = 0;
    let length = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
    // SAFETY: handle is live and buffer has length readable bytes. Synchronous
    // writes must reach the OS before returning; YSA does not run Rust's exit hooks.
    if unsafe {
        windows_sys::Win32::Storage::FileSystem::WriteFile(
            handle.as_raw_handle(),
            buffer.as_ptr(),
            length,
            &raw mut count,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(error(std::io::Error::last_os_error()));
    }
    Ok(count as usize)
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_file_duplicate(fd: i32) -> i32 {
    number((|| {
        if (0..=2).contains(&fd) {
            let handle = standard_handle(fd)?.try_clone_to_owned().map_err(error)?;
            return handles().insert(Resource::File(OpenFile {
                file: File::from(handle),
                readable: fd == 0,
                writable: fd != 0,
                append: false,
            }));
        }
        handles().duplicate(fd)
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_directory_never_redirects_to_replacement() -> Result<(), Box<dyn std::error::Error>>
    {
        let root = std::env::temp_dir().join(format!("ysa-directory-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let original = root.join("original");
        let moved = root.join("moved");
        std::fs::create_dir(&original)?;
        let file = open_directory(&original).map_err(std::io::Error::from_raw_os_error)?;
        std::fs::rename(&original, &moved)?;
        std::fs::create_dir(&original)?;
        match directory_path(&file) {
            Ok(path) => {
                std::fs::write(path.join("child"), b"retained directory")?;
                assert_eq!(std::fs::read(moved.join("child"))?, b"retained directory");
            }
            // Wine returns the opened name after renaming. This must fail explicitly.
            Err(code) => {
                assert!(
                    std::env::var_os("YSA_REQUIRE_DIRECTORY_RENAME").is_none(),
                    "native Windows must resolve the renamed directory, received {code}"
                );
                assert_eq!(code, -95);
            }
        }
        assert_eq!(std::fs::read_dir(&original)?.count(), 0);
        std::fs::remove_dir(&original)?;
        std::fs::write(&original, b"replacement file")?;
        let descriptor = handles()
            .insert(Resource::Directory {
                file,
                entries: None,
            })
            .map_err(std::io::Error::from_raw_os_error)?;
        let mut stat = Stat { size: 0, mode: 0 };
        assert_eq!(ysa_windows_fstat(descriptor, &raw mut stat), 0);
        assert_eq!(stat.mode, 16384);
        assert_eq!(ysa_windows_close(descriptor), 0);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
