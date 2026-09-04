//! Executable discovery, LLVM stack-map parsing, and root resolution.

use super::{
    ExecutableImage, SafepointContext, StackMapFunction, StackMapLocation, StackMapLocationKind,
    StackMapRecord, StackMapSection,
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

pub(super) fn capture_current_stack_roots(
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

#[cfg(target_arch = "x86_64")]
fn safepoint_register_value(context: &SafepointContext, register: u16) -> Option<usize> {
    Some(match register {
        0 => context.rax,
        1 => context.rdx,
        2 => context.rcx,
        3 => context.rbx,
        4 => context.rsi,
        5 => context.rdi,
        6 => context.rbp,
        // LLVM records x86 stack locations relative to RSP after the statepoint call returns.
        // The assembly shim stores that continuation value rather than the entry RSP that points
        // at the call's return-address word.
        7 => context.rsp,
        8 => context.r8,
        9 => context.r9,
        10 => context.r10,
        11 => context.r11,
        12 => context.r12,
        13 => context.r13,
        14 => context.r14,
        15 => context.r15,
        16 => context.return_address,
        _ => return None,
    })
}

#[cfg(target_arch = "aarch64")]
fn safepoint_register_value(context: &SafepointContext, register: u16) -> Option<usize> {
    let registers = [
        context.x0,
        context.x1,
        context.x2,
        context.x3,
        context.x4,
        context.x5,
        context.x6,
        context.x7,
        context.x8,
        context.x9,
        context.x10,
        context.x11,
        context.x12,
        context.x13,
        context.x14,
        context.x15,
        context.x16,
        context.x17,
        context.x18,
        context.x19,
        context.x20,
        context.x21,
        context.x22,
        context.x23,
        context.x24,
        context.x25,
        context.x26,
        context.x27,
        context.x28,
        context.x29,
        context.x30,
    ];
    match register {
        0..=30 => registers.get(usize::from(register)).copied(),
        31 => Some(context.sp),
        _ => None,
    }
}

fn is_stack_pointer_register(dwarf_register: u16) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        dwarf_register == 7
    }
    #[cfg(target_arch = "aarch64")]
    {
        dwarf_register == 31
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let _ = dwarf_register;
        false
    }
}

fn resolve_statepoint_roots_with_registers(
    stack_maps: &StackMapSection,
    record: &StackMapRecord,
    mut register_value: impl FnMut(u16) -> Option<usize>,
) -> Result<Vec<usize>, String> {
    if record.live_out_count != 0 {
        return Err(format!(
            "statepoint unexpectedly contains {} live-out entries",
            record.live_out_count
        ));
    }
    let locations = &record.locations;
    if locations.len() < 3 {
        return Err(format!(
            "expected at least three statepoint metadata locations, found {}",
            locations.len()
        ));
    }
    let deopt_count = location_constant(stack_maps, locations[2])?;
    let relocation_start = 3usize
        .checked_add(deopt_count)
        .ok_or_else(|| "statepoint deopt location count overflowed".to_string())?;
    let relocations = locations.get(relocation_start..).ok_or_else(|| {
        format!(
            "statepoint declares {deopt_count} deopt locations but has only {} locations",
            locations.len()
        )
    })?;
    if !relocations.len().is_multiple_of(2) {
        return Err(format!(
            "statepoint relocation section contains {} locations instead of base/derived pairs",
            relocations.len()
        ));
    }

    let mut roots = Vec::with_capacity(relocations.len() / 2);
    for pair in relocations.chunks_exact(2) {
        let pointer_size = u16::try_from(std::mem::size_of::<usize>())
            .map_err(|_| "host pointer size does not fit LLVM metadata".to_string())?;
        if pair[0].size != pointer_size || pair[1].size != pointer_size {
            return Err(format!(
                "statepoint relocation pair has sizes {}/{} but YSA requires pointer-sized ({pointer_size}) locations",
                pair[0].size, pair[1].size
            ));
        }
        let base =
            resolve_stack_map_location_with_registers(stack_maps, pair[0], &mut register_value);
        let derived =
            resolve_stack_map_location_with_registers(stack_maps, pair[1], &mut register_value);
        if let Some(root) = base
            .filter(|root| *root != 0)
            .or_else(|| derived.filter(|root| *root != 0))
        {
            roots.push(root);
        }
    }
    Ok(roots)
}

fn location_constant(
    stack_maps: &StackMapSection,
    location: StackMapLocation,
) -> Result<usize, String> {
    match location.kind {
        StackMapLocationKind::Constant => usize::try_from(location.offset_or_small_constant)
            .map_err(|_| "negative statepoint constant".to_string()),
        StackMapLocationKind::ConstIndex => usize::try_from(location.offset_or_small_constant)
            .ok()
            .and_then(|index| stack_maps.constants.get(index))
            .and_then(|value| usize::try_from(*value).ok())
            .ok_or_else(|| "invalid statepoint constant-table index".to_string()),
        _ => Err("statepoint deopt count is not encoded as a constant".to_string()),
    }
}

pub(super) fn find_stack_map_record(
    stack_maps: &StackMapSection,
    relative_pc: usize,
) -> Option<(&StackMapRecord, &StackMapFunction)> {
    let mut record_index = 0usize;
    for function in &stack_maps.functions {
        let function_start = usize::try_from(function.address).unwrap_or_else(|_| {
            panic!(
                "stack map function address `{:#x}` does not fit the host pointer width",
                function.address
            )
        });
        let _ = usize::try_from(function.stack_size).unwrap_or_else(|_| {
            panic!(
                "stack map frame size `{}` does not fit the host pointer width",
                function.stack_size
            )
        });
        let record_count = usize::try_from(function.record_count).unwrap_or_else(|_| {
            panic!(
                "stack map record count `{}` does not fit the host pointer width",
                function.record_count
            )
        });
        let record_end = record_index.checked_add(record_count).unwrap_or_else(|| {
            panic!("stack map record range overflowed at index `{record_index}`")
        });
        let function_records = stack_maps
            .records
            .get(record_index..record_end)
            .unwrap_or_else(|| {
                panic!(
                    "stack map function references records `{record_index}..{record_end}` but only `{}` records exist",
                    stack_maps.records.len()
                )
            });
        record_index += record_count;
        for record in function_records {
            let record_pc = function_start.saturating_add(record.instruction_offset as usize);
            if record_pc == relative_pc {
                return Some((record, function));
            }
        }
    }
    None
}

fn resolve_stack_map_location_with_registers(
    stack_maps: &StackMapSection,
    location: StackMapLocation,
    register_value: &mut impl FnMut(u16) -> Option<usize>,
) -> Option<usize> {
    match location.kind {
        StackMapLocationKind::Register => register_value(location.dwarf_reg_num),
        StackMapLocationKind::Direct => {
            let base = register_value(location.dwarf_reg_num)?;
            Some(base.wrapping_add_signed(location.offset_or_small_constant as isize))
        }
        StackMapLocationKind::Indirect => {
            let base = register_value(location.dwarf_reg_num)?;
            let address = base.wrapping_add_signed(location.offset_or_small_constant as isize);
            // SAFETY: LLVM stack map locations are generated for the current machine state at the
            // safepoint. Reading a machine-word from a recorded indirect location is how the exact
            // runtime materializes a spilled root value.
            Some(unsafe { *(address as *const usize) })
        }
        StackMapLocationKind::Constant => usize::try_from(location.offset_or_small_constant).ok(),
        StackMapLocationKind::ConstIndex => usize::try_from(location.offset_or_small_constant)
            .ok()
            .and_then(|index| stack_maps.constants.get(index))
            .and_then(|value| usize::try_from(*value).ok()),
    }
}

pub(super) fn load_current_process_executable() -> Result<Option<ExecutableImage>, String> {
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

pub(super) fn parse_stack_map_section(
    bytes: &[u8],
    load_bias: usize,
) -> Result<Option<StackMapSection>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() < 16 {
        return Err("LLVM stack map section is too small".to_string());
    }

    let version = bytes[0];
    if version != 3 {
        return Err(format!("unsupported LLVM stack map version `{version}`"));
    }
    if bytes[1] != 0 || read_u16(bytes, 2)? != 0 {
        return Err("LLVM stack map header reserved fields must be zero".to_string());
    }

    let mut cursor = 4usize;
    let function_count = read_u32(bytes, cursor)? as usize;
    cursor += 4;
    let constant_count = read_u32(bytes, cursor)? as usize;
    cursor += 4;
    let record_count = read_u32(bytes, cursor)? as usize;
    cursor += 4;

    let mut functions = Vec::with_capacity(function_count);
    for _ in 0..function_count {
        let address = read_u64(bytes, cursor)?;
        let stack_size = read_u64(bytes, cursor + 8)?;
        let record_count = read_u64(bytes, cursor + 16)?;
        functions.push(StackMapFunction {
            address,
            stack_size,
            record_count,
        });
        cursor += 24;
    }

    let mut constants = Vec::with_capacity(constant_count);
    for _ in 0..constant_count {
        constants.push(read_u64(bytes, cursor)?);
        cursor += 8;
    }

    let mut records = Vec::with_capacity(record_count);
    for _ in 0..record_count {
        let patch_point_id = read_u64(bytes, cursor)?;
        let instruction_offset = read_u32(bytes, cursor + 8)?;
        let _record_flags = read_u16(bytes, cursor + 12)?;
        let location_count = read_u16(bytes, cursor + 14)? as usize;
        cursor += 16;

        let mut locations = Vec::with_capacity(location_count);
        for _ in 0..location_count {
            let kind = parse_stack_map_location_kind(bytes[cursor])?;
            if bytes[cursor + 1] != 0 {
                return Err("LLVM stack map location reserved byte must be zero".to_string());
            }
            let size = read_u16(bytes, cursor + 2)?;
            let dwarf_reg_num = read_u16(bytes, cursor + 4)?;
            if read_u16(bytes, cursor + 6)? != 0 {
                return Err("LLVM stack map location reserved field must be zero".to_string());
            }
            let offset_or_small_constant = read_i32(bytes, cursor + 8)?;
            locations.push(StackMapLocation {
                kind,
                size,
                dwarf_reg_num,
                offset_or_small_constant,
            });
            cursor += 12;
        }

        cursor = align_up(cursor, 8)?;
        let _padding = read_u16(bytes, cursor)?;
        let live_out_count = read_u16(bytes, cursor + 2)? as usize;
        cursor += 4;

        for _ in 0..live_out_count {
            let _dwarf_reg_num = read_u16(bytes, cursor)?;
            if bytes[cursor + 2] != 0 {
                return Err("LLVM stack map live-out reserved byte must be zero".to_string());
            }
            let _ = bytes[cursor + 3];
            cursor += 4;
        }

        cursor = align_up(cursor, 8)?;
        records.push(StackMapRecord {
            patch_point_id,
            instruction_offset,
            locations,
            live_out_count: u16::try_from(live_out_count)
                .map_err(|_| "LLVM live-out count does not fit u16".to_string())?,
        });
    }

    if cursor != bytes.len() {
        return Err(format!(
            "LLVM stack map parser ended at byte `{cursor}` but section length is `{}`",
            bytes.len()
        ));
    }

    Ok(Some(StackMapSection {
        load_bias,
        functions,
        constants,
        records,
    }))
}

pub(super) fn parse_stack_map_location_kind(byte: u8) -> Result<StackMapLocationKind, String> {
    match byte {
        0x1 => Ok(StackMapLocationKind::Register),
        0x2 => Ok(StackMapLocationKind::Direct),
        0x3 => Ok(StackMapLocationKind::Indirect),
        0x4 => Ok(StackMapLocationKind::Constant),
        0x5 => Ok(StackMapLocationKind::ConstIndex),
        other => Err(format!(
            "unsupported LLVM stack map location kind `{other}`"
        )),
    }
}

pub(super) fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = slice_at(bytes, offset, 2)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

pub(super) fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = slice_at(bytes, offset, 4)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(super) fn read_i32(bytes: &[u8], offset: usize) -> Result<i32, String> {
    let slice = slice_at(bytes, offset, 4)?;
    Ok(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(super) fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let slice = slice_at(bytes, offset, 8)?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

pub(super) fn slice_at(bytes: &[u8], offset: usize, size: usize) -> Result<&[u8], String> {
    let end = offset
        .checked_add(size)
        .ok_or_else(|| format!("byte range `{offset}..` overflowed"))?;
    bytes
        .get(offset..end)
        .ok_or_else(|| format!("byte range `{offset}..{end}` is out of bounds"))
}

pub(super) fn read_c_string(bytes: &[u8], offset: usize) -> Option<&str> {
    let tail = bytes.get(offset..)?;
    let end = tail.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&tail[..end]).ok()
}

pub(super) fn align_up(value: usize, alignment: usize) -> Result<usize, String> {
    let remainder = value % alignment;
    if remainder == 0 {
        return Ok(value);
    }
    value
        .checked_add(alignment - remainder)
        .ok_or_else(|| format!("alignment overflowed for value `{value}`"))
}

fn usize_from_u64(value: u64, description: &str) -> Result<usize, String> {
    usize::try_from(value)
        .map_err(|_| format!("{description} `{value}` does not fit the host pointer width"))
}
