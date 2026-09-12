//! PE image discovery and Windows x64 unwind metadata.

use super::{
    ExecutableImage, SafepointContext, StackMapSection, find_stack_map_record,
    parse_stack_map_section, read_c_string, read_u16, read_u32, read_u64,
    resolve_statepoint_roots_with_registers, slice_at,
};
use windows_sys::Win32::System::{
    Diagnostics::Debug::{CONTEXT, RtlCaptureContext, RtlLookupFunctionEntry, RtlVirtualUnwind},
    LibraryLoader::GetModuleHandleW,
};

// Windows requires 16-byte CONTEXT alignment; the generated bindings use natural alignment.
#[repr(C, align(16))]
struct AlignedContext(CONTEXT);

pub(crate) fn capture_current_stack_roots(
    stack_maps: &StackMapSection,
    saved: &SafepointContext,
) -> Vec<usize> {
    let mut storage = AlignedContext(CONTEXT::default());
    let context = &mut storage.0;
    // SAFETY: the output is writable CONTEXT storage with Windows' required 16-byte alignment.
    unsafe { RtlCaptureContext(context) };
    context.Rax = saved.rax as u64;
    context.Rbx = saved.rbx as u64;
    context.Rcx = saved.rcx as u64;
    context.Rdx = saved.rdx as u64;
    context.Rsi = saved.rsi as u64;
    context.Rdi = saved.rdi as u64;
    context.Rbp = saved.rbp as u64;
    context.Rsp = saved.rsp as u64;
    context.R8 = saved.r8 as u64;
    context.R9 = saved.r9 as u64;
    context.R10 = saved.r10 as u64;
    context.R11 = saved.r11 as u64;
    context.R12 = saved.r12 as u64;
    context.R13 = saved.r13 as u64;
    context.R14 = saved.r14 as u64;
    context.R15 = saved.r15 as u64;
    context.Rip = saved.return_address as u64;
    let mut roots = Vec::new();
    while context.Rip != 0 {
        if let Some(pc) = usize::try_from(context.Rip)
            .ok()
            .and_then(|pc| pc.checked_sub(stack_maps.load_bias))
            && let Some((record, _)) = find_stack_map_record(stack_maps, pc)
        {
            let frame_roots = resolve_statepoint_roots_with_registers(stack_maps, record, |reg| {
                register_value(context, reg)
            })
            .unwrap_or_else(|error| {
                panic!(
                    "failed to capture statepoint {:#x} roots: {error}",
                    record.patch_point_id
                )
            });
            roots.extend(frame_roots);
        }
        let previous_sp = context.Rsp;
        unwind_frame(context);
        assert!(
            context.Rip == 0 || context.Rsp > previous_sp,
            "GC stack unwind did not advance"
        );
    }
    roots
}

fn register_value(context: &CONTEXT, register: u16) -> Option<usize> {
    let values = [
        context.Rax,
        context.Rdx,
        context.Rcx,
        context.Rbx,
        context.Rsi,
        context.Rdi,
        context.Rbp,
        context.Rsp,
        context.R8,
        context.R9,
        context.R10,
        context.R11,
        context.R12,
        context.R13,
        context.R14,
        context.R15,
        context.Rip,
    ];
    values
        .get(usize::from(register))
        .and_then(|value| usize::try_from(*value).ok())
}

fn unwind_frame(context: &mut CONTEXT) {
    let mut image_base = 0;
    // SAFETY: the context describes a live frame in the calling thread. Windows owns its unwind
    // tables; all output pointers refer to local storage for the duration of these calls.
    unsafe {
        let entry = RtlLookupFunctionEntry(context.Rip, &raw mut image_base, std::ptr::null_mut());
        if entry.is_null() {
            // Windows leaf functions have no unwind record and keep the return address at RSP.
            context.Rip = (context.Rsp as *const u64).read();
            context.Rsp += 8;
        } else {
            let mut handler_data = std::ptr::null_mut();
            let mut frame = 0;
            RtlVirtualUnwind(
                0,
                image_base,
                context.Rip,
                entry,
                context,
                &raw mut handler_data,
                &raw mut frame,
                std::ptr::null_mut(),
            );
        }
    }
}

pub(crate) fn load_current_process_executable() -> Result<Option<ExecutableImage>, String> {
    let path =
        std::env::current_exe().map_err(|error| format!("could not locate executable: {error}"))?;
    let bytes =
        std::fs::read(&path).map_err(|error| format!("could not read executable: {error}"))?;
    let pe = read_u32(&bytes, 0x3c)? as usize;
    if slice_at(&bytes, pe, 4)? != b"PE\0\0" || read_u16(&bytes, pe + 24)? != 0x20b {
        return Err("expected a PE32+ executable".to_string());
    }
    let preferred_base = read_u64(&bytes, pe + 48)?;
    // SAFETY: a null module name requests the current executable without changing its lifetime.
    let actual_base = unsafe { GetModuleHandleW(std::ptr::null()) }.addr();
    if actual_base == 0 {
        return Err("could not locate the loaded executable".to_string());
    }
    let load_bias = actual_base;
    let mut stack_maps = match find_pe_stack_maps(&bytes, pe)? {
        Some(section) => parse_stack_map_section(section, load_bias)?,
        None => None,
    };
    if let Some(maps) = &mut stack_maps {
        for function in &mut maps.functions {
            function.address = function
                .address
                .checked_sub(preferred_base)
                .ok_or_else(|| "PE stack-map function is below the image base".to_string())?;
        }
    }
    Ok(Some(ExecutableImage { stack_maps }))
}

fn find_pe_stack_maps(bytes: &[u8], pe: usize) -> Result<Option<&[u8]>, String> {
    let count = usize::from(read_u16(bytes, pe + 6)?);
    let headers = pe + 24 + usize::from(read_u16(bytes, pe + 20)?);
    let symbols = read_u32(bytes, pe + 12)? as usize;
    let symbol_count = read_u32(bytes, pe + 16)? as usize;
    let strings = symbols + symbol_count * 18;
    for index in 0..count {
        let header = headers + index * 40;
        let raw_name = slice_at(bytes, header, 8)?;
        let name = if raw_name[0] == b'/' {
            let offset = std::str::from_utf8(raw_name)
                .map_err(|error| error.to_string())?
                .trim_end_matches('\0')[1..]
                .parse::<usize>()
                .map_err(|error| error.to_string())?;
            read_c_string(bytes, strings + offset)
                .ok_or_else(|| "invalid PE section name".to_string())?
        } else {
            std::str::from_utf8(raw_name)
                .map_err(|error| error.to_string())?
                .trim_end_matches('\0')
        };
        if name == ".llvm_stackmaps" {
            let size = read_u32(bytes, header + 8)? as usize;
            let offset = read_u32(bytes, header + 20)? as usize;
            return slice_at(bytes, offset, size).map(Some);
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{AlignedContext, find_pe_stack_maps};

    #[test]
    fn context_storage_meets_windows_alignment() {
        assert_eq!(std::mem::align_of::<AlignedContext>(), 16);
    }

    #[test]
    fn pe_stack_maps_resolve_long_section_names() {
        let mut bytes = vec![0; 512];
        let pe = 64;
        bytes[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes());
        bytes[pe + 12..pe + 16].copy_from_slice(&256u32.to_le_bytes());
        let header = pe + 24;
        bytes[header..header + 2].copy_from_slice(b"/4");
        bytes[header + 8..header + 12].copy_from_slice(&3u32.to_le_bytes());
        bytes[header + 20..header + 24].copy_from_slice(&400u32.to_le_bytes());
        bytes[260..276].copy_from_slice(b".llvm_stackmaps\0");
        bytes[400..403].copy_from_slice(&[3, 0, 0]);
        let section = find_pe_stack_maps(&bytes, pe)
            .unwrap_or_else(|error| panic!("valid PE section failed: {error}"));
        assert_eq!(section, Some(&[3, 0, 0][..]));
        assert!(find_pe_stack_maps(&bytes[..100], pe).is_err());
        bytes[header + 20..header + 24].copy_from_slice(&511u32.to_le_bytes());
        assert!(find_pe_stack_maps(&bytes, pe).is_err());
    }
}
