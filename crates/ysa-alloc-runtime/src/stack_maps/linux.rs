//! ELF discovery and DWARF stack unwinding.

use super::{
    ExecutableImage, SafepointContext, StackMapSection, find_stack_map_record,
    is_stack_pointer_register, parse_stack_map_section, read_c_string, read_u16, read_u32,
    read_u64, resolve_statepoint_roots_with_registers, safepoint_register_value, slice_at,
    usize_from_u64,
};

use std::ffi::c_void;

#[repr(C)]
struct UnwindContext {
    _private: [u8; 0],
}

type UnwindReasonCode = i32;
const UNWIND_NO_REASON: UnwindReasonCode = 0;
const UNWIND_END_OF_STACK: UnwindReasonCode = 5;

#[link(name = "gcc_s")]
unsafe extern "C" {
    fn _Unwind_Backtrace(
        callback: unsafe extern "C" fn(*mut UnwindContext, *mut c_void) -> UnwindReasonCode,
        argument: *mut c_void,
    ) -> UnwindReasonCode;
    fn _Unwind_GetIP(context: *mut UnwindContext) -> usize;
    fn _Unwind_GetGR(context: *mut UnwindContext, index: i32) -> usize;
    fn _Unwind_GetCFA(context: *mut UnwindContext) -> usize;
}

struct StackCapture<'a> {
    stack_maps: &'a StackMapSection,
    roots: Vec<usize>,
    error: Option<String>,
    immediate_pc: Option<usize>,
}

pub(crate) fn capture_current_stack_roots(
    stack_maps: &StackMapSection,
    context: &SafepointContext,
) -> Vec<usize> {
    let immediate_pc = context.return_address.checked_sub(stack_maps.load_bias);
    let mut immediate_roots = immediate_pc
        .and_then(|pc| find_stack_map_record(stack_maps, pc))
        .map(|(record, _)| {
            resolve_statepoint_roots_with_registers(stack_maps, record, |register| {
                safepoint_register_value(context, register)
            })
            .unwrap_or_else(|error| {
                panic!(
                    "failed to capture exact roots for immediate statepoint `{:#x}`: {error}",
                    record.patch_point_id
                )
            })
        })
        .unwrap_or_default();
    let mut capture = StackCapture {
        stack_maps,
        roots: Vec::new(),
        error: None,
        immediate_pc,
    };
    // SAFETY: `_Unwind_Backtrace` synchronously visits the calling thread's frames. The callback
    // only reads unwind registers and appends into `capture`, which remains alive for the call.
    let reason = unsafe {
        _Unwind_Backtrace(
            capture_unwind_frame,
            std::ptr::from_mut(&mut capture).cast::<c_void>(),
        )
    };
    if let Some(error) = capture.error {
        panic!("failed to capture exact GC stack roots: {error}");
    }
    assert!(
        matches!(reason, UNWIND_NO_REASON | UNWIND_END_OF_STACK),
        "GC stack unwind failed with reason code {reason}"
    );
    immediate_roots.append(&mut capture.roots);
    immediate_roots
}

unsafe extern "C" fn capture_unwind_frame(
    unwind_context: *mut UnwindContext,
    argument: *mut c_void,
) -> UnwindReasonCode {
    // SAFETY: both pointers are supplied by the synchronous `_Unwind_Backtrace` invocation above.
    let Some(capture) = (unsafe { argument.cast::<StackCapture<'_>>().as_mut() }) else {
        return UNWIND_END_OF_STACK;
    };
    // SAFETY: libgcc supplies a live unwind context for the duration of this callback.
    let instruction_pointer = unsafe { _Unwind_GetIP(unwind_context) };
    let Some(relative_pc) = instruction_pointer.checked_sub(capture.stack_maps.load_bias) else {
        return UNWIND_NO_REASON;
    };
    if capture.immediate_pc == Some(relative_pc) {
        return UNWIND_NO_REASON;
    }
    let Some((record, function)) = find_stack_map_record(capture.stack_maps, relative_pc) else {
        return UNWIND_NO_REASON;
    };
    #[cfg(target_arch = "x86_64")]
    let Ok(stack_size) = usize::try_from(function.stack_size) else {
        capture.error = Some(format!(
            "statepoint function stack size `{}` does not fit this target",
            function.stack_size
        ));
        return UNWIND_END_OF_STACK;
    };
    #[cfg(not(target_arch = "x86_64"))]
    let _ = function;
    let roots = resolve_statepoint_roots_with_registers(capture.stack_maps, record, |register| {
        if is_stack_pointer_register(register) {
            #[cfg(target_arch = "x86_64")]
            {
                // Generated GC functions require a frame pointer. LLVM's x86 stack size includes
                // the saved RBP word, so reconstruct the continuation RSP from the unwound RBP.
                // SAFETY: libgcc supplies a live unwind context for this callback and DWARF 6 is
                // RBP on x86-64.
                let frame_pointer = unsafe { _Unwind_GetGR(unwind_context, 6) };
                return frame_pointer
                    .checked_sub(stack_size.checked_sub(std::mem::size_of::<usize>())?);
            }
            #[cfg(target_arch = "aarch64")]
            {
                // AArch64 keeps the return address in the link register, so `bl` does not move SP.
                // The unwind CFA for the caller frame is therefore LLVM's continuation SP exactly.
                // SAFETY: libgcc supplies a live unwind context for this callback.
                let cfa = unsafe { _Unwind_GetCFA(unwind_context) };
                return Some(cfa);
            }
        }
        // SAFETY: the requested DWARF register number came from LLVM's stack-map record for this
        // frame and the unwind context is live for this callback.
        Some(unsafe { _Unwind_GetGR(unwind_context, i32::from(register)) })
    });
    match roots {
        Ok(roots) => capture.roots.extend(roots),
        Err(error) => {
            capture.error = Some(format!(
                "statepoint `{:#x}` at `{instruction_pointer:#x}`: {error}",
                record.patch_point_id
            ));
            return UNWIND_END_OF_STACK;
        }
    }
    UNWIND_NO_REASON
}

pub(crate) fn load_current_process_executable() -> Result<Option<ExecutableImage>, String> {
    let executable = std::env::current_exe()
        .map_err(|error| format!("could not determine current executable path: {error}"))?;
    let bytes = std::fs::read(&executable)
        .map_err(|error| format!("could not read `{}`: {error}", executable.display()))?;
    let load_bias = current_process_load_bias(&bytes, &executable)?;
    let stack_maps = match find_elf_section(&bytes, ".llvm_stackmaps")? {
        Some(section) => parse_stack_map_section(section, load_bias)?,
        None => None,
    };
    Ok(Some(ExecutableImage { stack_maps }))
}

pub(super) fn find_elf_section<'a>(
    bytes: &'a [u8],
    name: &str,
) -> Result<Option<&'a [u8]>, String> {
    if bytes.len() < 64 {
        return Err("ELF image is too small".to_string());
    }
    if &bytes[0..4] != b"\x7fELF" {
        return Err("current executable is not an ELF image".to_string());
    }
    if bytes[4] != 2 {
        return Err(format!("unsupported ELF class `{}`", bytes[4]));
    }
    if bytes[5] != 1 {
        return Err(format!("unsupported ELF endianness `{}`", bytes[5]));
    }

    let section_header_offset = usize_from_u64(read_u64(bytes, 40)?, "section header offset")?;
    let section_header_entry_size = read_u16(bytes, 58)? as usize;
    let section_header_count = read_u16(bytes, 60)? as usize;
    let section_name_table_index = read_u16(bytes, 62)? as usize;

    if section_header_entry_size < 64 {
        return Err(format!(
            "unsupported ELF section header entry size `{section_header_entry_size}`"
        ));
    }
    if section_header_count == 0 {
        return Ok(None);
    }
    let section_headers_end = section_header_offset
        .checked_add(section_header_entry_size.saturating_mul(section_header_count))
        .ok_or_else(|| "ELF section header table overflowed".to_string())?;
    if section_headers_end > bytes.len() {
        return Err("ELF section header table extends past file end".to_string());
    }
    if section_name_table_index >= section_header_count {
        return Err(format!(
            "ELF section name table index `{section_name_table_index}` is out of range"
        ));
    }

    let string_header_offset =
        section_header_offset + section_name_table_index * section_header_entry_size;
    let string_table_offset = usize_from_u64(
        read_u64(bytes, string_header_offset + 24)?,
        "section-name table offset",
    )?;
    let string_table_size = usize_from_u64(
        read_u64(bytes, string_header_offset + 32)?,
        "section-name table size",
    )?;
    let string_table = slice_at(bytes, string_table_offset, string_table_size)?;

    for index in 0..section_header_count {
        let header_offset = section_header_offset + index * section_header_entry_size;
        let name_offset = read_u32(bytes, header_offset)? as usize;
        let section_name = read_c_string(string_table, name_offset)
            .ok_or_else(|| format!("ELF section name offset `{name_offset}` is invalid"))?;
        if section_name != name {
            continue;
        }
        let offset = usize_from_u64(read_u64(bytes, header_offset + 24)?, "section offset")?;
        let size = usize_from_u64(read_u64(bytes, header_offset + 32)?, "section size")?;
        return slice_at(bytes, offset, size).map(Some);
    }
    Ok(None)
}

pub(super) fn current_process_load_bias(
    bytes: &[u8],
    executable: &std::path::Path,
) -> Result<usize, String> {
    let mapping_start = load_mapping_start(executable)?;
    let base_virtual_address = elf_base_virtual_address(bytes)?;
    mapping_start
        .checked_sub(base_virtual_address)
        .ok_or_else(|| {
            format!(
                "process mapping start `{mapping_start:#x}` is below ELF base virtual address `{base_virtual_address:#x}`"
            )
        })
}

pub(super) fn load_mapping_start(executable: &std::path::Path) -> Result<usize, String> {
    let executable = executable
        .canonicalize()
        .map_err(|error| format!("could not canonicalize `{}`: {error}", executable.display()))?;
    let maps = std::fs::read_to_string("/proc/self/maps")
        .map_err(|error| format!("could not read `/proc/self/maps`: {error}"))?;
    for line in maps.lines() {
        let mut parts = line.split_whitespace();
        let Some(range) = parts.next() else { continue };
        let Some(perms) = parts.next() else { continue };
        let Some(offset) = parts.next() else { continue };
        let _dev = parts.next();
        let _inode = parts.next();
        let Some(path) = parts.next() else { continue };
        if path != executable.to_string_lossy() {
            continue;
        }
        if offset != "00000000" || !perms.contains('r') {
            continue;
        }
        let Some((start, _end)) = range.split_once('-') else {
            return Err(format!("invalid mapping range `{range}`"));
        };
        return usize::from_str_radix(start, 16)
            .map_err(|error| format!("invalid mapping start `{start}`: {error}"));
    }
    Err(format!(
        "could not find a `/proc/self/maps` entry for `{}` with file offset 0",
        executable.display()
    ))
}

pub(super) fn elf_base_virtual_address(bytes: &[u8]) -> Result<usize, String> {
    if bytes.len() < 64 {
        return Err("ELF image is too small".to_string());
    }
    let program_header_offset = usize_from_u64(read_u64(bytes, 32)?, "program header offset")?;
    let program_header_entry_size = read_u16(bytes, 54)? as usize;
    let program_header_count = read_u16(bytes, 56)? as usize;
    if program_header_entry_size < 56 {
        return Err(format!(
            "unsupported ELF program header entry size `{program_header_entry_size}`"
        ));
    }
    let mut base = None;
    for index in 0..program_header_count {
        let header_offset = program_header_offset + index * program_header_entry_size;
        if read_u32(bytes, header_offset)? != 1 {
            continue;
        }
        if read_u64(bytes, header_offset + 8)? != 0 {
            continue;
        }
        let vaddr = usize_from_u64(
            read_u64(bytes, header_offset + 16)?,
            "load segment virtual address",
        )?;
        base = Some(vaddr);
        break;
    }
    base.ok_or_else(|| "could not find ELF PT_LOAD segment with file offset 0".to_string())
}
