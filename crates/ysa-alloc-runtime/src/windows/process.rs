//! Windows process services.

use super::{HashMap, Mutex, OnceLock, error, lock, status, text};
use std::process::{Child, Command};

#[repr(C)]
struct StringView {
    length: usize,
    pointer: *const u8,
}
#[repr(C)]
struct Stdio {
    input: i32,
    output: i32,
    error: i32,
}

fn children() -> &'static Mutex<HashMap<u32, Child>> {
    static CHILDREN: OnceLock<Mutex<HashMap<u32, Child>>> = OnceLock::new();
    CHILDREN.get_or_init(|| Mutex::new(HashMap::new()))
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_spawn(
    executable: *const u8,
    length: usize,
    arguments: *const StringView,
    count: usize,
    stdio: *const Stdio,
    out: *mut u32,
) -> i32 {
    status((|| {
        if out.is_null()
            || stdio.is_null()
            || count > isize::MAX as usize / std::mem::size_of::<StringView>()
            || (count != 0 && arguments.is_null())
        {
            return Err(-22);
        }
        let mut command = Command::new(text(executable, length)?);
        for index in 0..count {
            // SAFETY: std.process supplies count consecutive string descriptors.
            let argument = unsafe { &*arguments.add(index) };
            command.arg(text(argument.pointer, argument.length)?);
        }
        // SAFETY: the platform caller supplies a live Stdio value for this call.
        let stdio = unsafe { &*stdio };
        if stdio.input != -2 {
            command.stdin(super::file::child_stdio(stdio.input)?);
        }
        if stdio.output != -2 {
            command.stdout(super::file::child_stdio(stdio.output)?);
        }
        if stdio.error != -2 {
            command.stderr(super::file::child_stdio(stdio.error)?);
        }
        let child = command.spawn().map_err(error)?;
        let id = child.id();
        lock(children()).insert(id, child);
        // SAFETY: out is valid writable process ID storage.
        unsafe {
            out.write(id);
        }
        Ok(())
    })())
}
#[unsafe(no_mangle)]
extern "C" fn ysa_windows_wait(id: u32, blocking: i32, output: *mut i32, ready: *mut i32) -> i32 {
    status((|| {
        if output.is_null() || ready.is_null() || !matches!(blocking, 0 | 1) {
            return Err(-22);
        }
        let mut child = lock(children()).remove(&id).ok_or(-22)?;
        let result = if blocking == 1 {
            child.wait().map(Some)
        } else {
            child.try_wait()
        };
        let exit = match result {
            Ok(Some(exit)) => exit,
            Ok(None) => {
                lock(children()).insert(id, child);
                // SAFETY: ready is valid output storage for this call.
                unsafe {
                    ready.write(0);
                }
                return Ok(());
            }
            Err(err) => {
                lock(children()).insert(id, child);
                return Err(error(err));
            }
        };
        let code = exit.code().ok_or(-5)?;
        // SAFETY: both outputs are writable; preserve the full Windows exit code.
        unsafe {
            output.write(code);
            ready.write(1);
        }
        Ok(())
    })())
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_terminate(id: u32) -> i32 {
    status(
        lock(children())
            .get_mut(&id)
            .ok_or(-22)
            .and_then(|child| child.kill().map_err(error)),
    )
}

#[unsafe(no_mangle)]
extern "C" fn ysa_windows_parent_id(output: *mut u32) -> i32 {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    status((|| {
        if output.is_null() {
            return Err(-22);
        }
        // SAFETY: snapshot ownership is released below; PROCESSENTRY32W is plain output storage.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(error(std::io::Error::last_os_error()));
            }
            let mut entry = PROCESSENTRY32W {
                dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).map_err(|_| -22)?,
                ..Default::default()
            };
            let mut found = Process32FirstW(snapshot, &raw mut entry);
            while found != 0 && entry.th32ProcessID != std::process::id() {
                found = Process32NextW(snapshot, &raw mut entry);
            }
            let failure = std::io::Error::last_os_error();
            CloseHandle(snapshot);
            if found == 0 {
                if failure.raw_os_error() == Some(ERROR_NO_MORE_FILES.cast_signed()) {
                    output.write(0);
                    return Ok(());
                }
                return Err(error(failure));
            }
            output.write(entry.th32ParentProcessID);
            Ok(())
        }
    })())
}
