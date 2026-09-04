//! allocation evaluation.
pub(super) use super::slices::{
    RuntimeAllocRequest, require_slice_allocation, require_slice_value, runtime_usize,
};
use super::variant::default_runtime_value_for_type;
use crate::heap::RuntimeState;
use crate::types::{RuntimeError, RuntimePointer, RuntimeSlice, RuntimeValue};
use ysa_diagnostics::Span;
use ysa_mir::MirModule;
use ysa_sema::{AllocatorKind, Type};
pub(super) fn eval_alloc(
    module: &MirModule,
    request: RuntimeAllocRequest<'_>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeAllocRequest {
        span,
        allocator_value,
        result_ty,
        element_ty,
        count,
        frame,
    } = request;
    let allocator = require_allocator_value(module, span, allocator_value)?;
    require_allocator_result_type(module, span, allocator, result_ty)?;
    let count = runtime_usize(
        module,
        span,
        count,
        "runtime allocation requires an integer count",
        "runtime allocation count must be non-negative",
    )?;
    if matches!(allocator, AllocatorKind::Gc) && !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "GC allocation requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let mut elements = Vec::with_capacity(count);
    for _ in 0..count {
        elements.push(default_runtime_value_for_type(module, element_ty)?);
    }
    let allocation = state
        .heap
        .allocate(allocator, elements, Some(element_ty.clone()))
        .ok_or_else(|| {
            RuntimeError::message(
                "runtime heap allocation identifier space exhausted",
                module.source_path.clone(),
                Some(span),
            )
        })?;
    if matches!(allocator, AllocatorKind::Stack) {
        state.record_frame_allocation(frame, allocation)?;
    }
    match result_ty {
        Type::Pointer { .. } => Ok(RuntimeValue::Pointer(RuntimePointer::Heap {
            allocation,
            element_index: 0,
            projections: Vec::new(),
        })),
        Type::Slice { .. } => Ok(RuntimeValue::Slice(RuntimeSlice {
            allocation: Some(allocation),
            offset: 0,
            len: count,
        })),
        _ => Err(RuntimeError::message(
            format!(
                "runtime allocation requires pointer or slice result, got `{}`",
                display_type(result_ty)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

pub(super) fn eval_collect(
    module: &MirModule,
    span: Span,
    gc: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    if !matches!(gc, RuntimeValue::Gc) {
        return Err(RuntimeError::message(
            "@collect expects a GC value",
            module.source_path.clone(),
            Some(span),
        ));
    }
    if !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "GC collection requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let collected = state.collect_garbage();
    let collected = i64::try_from(collected).map_err(|_| {
        RuntimeError::message(
            "runtime GC collected allocation count does not fit in i64",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    Ok(RuntimeValue::Int(collected))
}

pub(super) fn eval_realloc(
    module: &MirModule,
    span: Span,
    allocator_value: &RuntimeValue,
    result_ty: &Type,
    value: RuntimeValue,
    count: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    require_allocator_result_type(module, span, allocator, result_ty)?;
    if matches!(allocator, AllocatorKind::Arena | AllocatorKind::Stack) {
        return Err(RuntimeError::message(
            format!(
                "allocator.realloc does not support `{}`",
                allocator.display()
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let new_len = runtime_usize(
        module,
        span,
        count,
        "runtime reallocation requires an integer count",
        "runtime reallocation count must be non-negative",
    )?;
    if matches!(allocator, AllocatorKind::Gc) && !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "GC reallocation requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let slice = require_slice_value(
        module,
        span,
        value,
        "allocator.realloc expects a slice value",
    )?;
    let old_allocation = require_slice_allocation(
        module,
        span,
        &slice,
        "allocator.realloc expects a heap-backed slice",
    )?;
    let old_elements = state.heap.clone_elements_for_realloc(
        old_allocation,
        allocator,
        module.source_path.clone(),
        span,
    )?;
    let mut new_elements = Vec::with_capacity(new_len);
    let preserved_len = slice.len.min(new_len);
    for element in old_elements
        .into_iter()
        .skip(slice.offset)
        .take(preserved_len)
    {
        new_elements.push(element);
    }
    let element_ty = match result_ty {
        Type::Slice { element, .. } => element.as_ref(),
        _ => {
            return Err(RuntimeError::message(
                "allocator.realloc requires a slice result type",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };
    for _ in preserved_len..new_len {
        new_elements.push(default_runtime_value_for_type(module, element_ty)?);
    }
    let allocation = state
        .heap
        .allocate(allocator, new_elements, Some(element_ty.clone()))
        .ok_or_else(|| {
            RuntimeError::message(
                "runtime heap allocation identifier space exhausted during reallocation",
                module.source_path.clone(),
                Some(span),
            )
        })?;
    if matches!(allocator, AllocatorKind::C) {
        state
            .heap
            .free_c_allocation(old_allocation, module.source_path.clone(), span)?;
    }
    Ok(RuntimeValue::Slice(RuntimeSlice {
        allocation: Some(allocation),
        offset: 0,
        len: new_len,
    }))
}

pub(super) fn eval_free(
    module: &MirModule,
    span: Span,
    allocator_value: &RuntimeValue,
    value: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    if !matches!(allocator, AllocatorKind::C) {
        return Err(RuntimeError::message(
            format!(
                "allocator.free only supports `{}`",
                AllocatorKind::C.display()
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let allocation = match value {
        RuntimeValue::Pointer(RuntimePointer::Heap { allocation, .. })
        | RuntimeValue::Slice(RuntimeSlice {
            allocation: Some(allocation),
            ..
        }) => *allocation,
        RuntimeValue::Pointer(RuntimePointer::Dangling | RuntimePointer::Frame { .. })
        | RuntimeValue::Slice(RuntimeSlice {
            allocation: None, ..
        }) => {
            return Err(RuntimeError::message(
                "allocator.free expects a heap-backed pointer or slice",
                module.source_path.clone(),
                Some(span),
            ));
        }
        _ => {
            return Err(RuntimeError::message(
                "allocator.free expects a pointer or slice value",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };
    state
        .heap
        .free_c_allocation(allocation, module.source_path.clone(), span)?;
    Ok(RuntimeValue::Unit)
}

pub(super) fn eval_mem_copy(
    module: &MirModule,
    span: Span,
    dst: RuntimeValue,
    src: RuntimeValue,
    count: Option<RuntimeValue>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let dst = require_slice_value(module, span, dst, "@memCopy destination must be a slice")?;
    let src = require_slice_value(module, span, src, "@memCopy source must be a slice")?;
    let count = match count {
        Some(count) => runtime_usize(
            module,
            span,
            &count,
            "@memCopyN count must be an integer",
            "@memCopyN count must be non-negative",
        )?,
        None => src.len,
    };
    if src.len < count {
        return Err(RuntimeError::message(
            format!(
                "@memCopy source is too short for {} elements, got {}",
                count, src.len
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    if dst.len < count {
        return Err(RuntimeError::message(
            format!(
                "@memCopy destination is too short for {} elements, got {}",
                count, dst.len
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let dst_allocation = require_slice_allocation(
        module,
        span,
        &dst,
        "@memCopy destination must have a backing allocation",
    )?;
    let src_allocation = require_slice_allocation(
        module,
        span,
        &src,
        "@memCopy source must have a backing allocation",
    )?;
    if dst_allocation == src_allocation && count != 0 {
        return Err(RuntimeError::message(
            "@memCopy does not allow overlapping slices; use @memMove when overlap is intended",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let copied = state
        .heap
        .allocation(src_allocation)
        .ok_or_else(|| {
            RuntimeError::message(
                "@memCopy source allocation was not found",
                module.source_path.clone(),
                Some(span),
            )
        })?
        .elements
        .get(src.offset..src.offset + count)
        .ok_or_else(|| {
            RuntimeError::message(
                "@memCopy source slice is out of bounds",
                module.source_path.clone(),
                Some(span),
            )
        })?
        .to_vec();
    let dst_record = state.heap.allocation_mut(dst_allocation).ok_or_else(|| {
        RuntimeError::message(
            "@memCopy destination allocation was not found",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let Some(dst_elements) = dst_record.elements.get_mut(dst.offset..dst.offset + count) else {
        return Err(RuntimeError::message(
            "@memCopy destination slice is out of bounds",
            module.source_path.clone(),
            Some(span),
        ));
    };
    dst_elements.clone_from_slice(&copied);
    Ok(RuntimeValue::Unit)
}

pub(super) fn eval_mem_set(
    module: &MirModule,
    span: Span,
    dst: RuntimeValue,
    value: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let dst = require_slice_value(module, span, dst, "@memSet destination must be a slice")?;
    let dst_allocation = require_slice_allocation(
        module,
        span,
        &dst,
        "@memSet destination must have a backing allocation",
    )?;
    let dst_record = state.heap.allocation_mut(dst_allocation).ok_or_else(|| {
        RuntimeError::message(
            "@memSet destination allocation was not found",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let Some(dst_elements) = dst_record
        .elements
        .get_mut(dst.offset..dst.offset + dst.len)
    else {
        return Err(RuntimeError::message(
            "@memSet destination slice is out of bounds",
            module.source_path.clone(),
            Some(span),
        ));
    };
    for element in dst_elements {
        *element = value.clone();
    }
    Ok(RuntimeValue::Unit)
}

pub(super) fn require_allocator_value(
    module: &MirModule,
    span: Span,
    allocator_value: &RuntimeValue,
) -> Result<AllocatorKind, RuntimeError> {
    let RuntimeValue::Allocator(actual) = allocator_value else {
        return Err(RuntimeError::message(
            "runtime allocation requires an allocator value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    Ok(*actual)
}

pub(super) fn require_allocator_result_type(
    module: &MirModule,
    span: Span,
    allocator: AllocatorKind,
    result_ty: &Type,
) -> Result<(), RuntimeError> {
    let result_gc_managed = match result_ty {
        Type::Pointer { gc_managed, .. } | Type::Slice { gc_managed, .. } => *gc_managed,
        _ => return Ok(()),
    };
    if result_gc_managed != matches!(allocator, AllocatorKind::Gc) {
        return Err(RuntimeError::message(
            format!(
                "allocator `{}` cannot produce result type `{}`",
                allocator.display(),
                display_type(result_ty)
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    Ok(())
}

pub(crate) fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
        Type::Allocator => "Allocator",
        Type::Gc => "GC",
        Type::Abi => "Abi",
        Type::Link => "Link",
        Type::LinkSet => "LinkSet",
        Type::MemoryOrder => "MemoryOrder",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::USize => "usize",
        Type::ISize => "isize",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice { .. } => "slice",
        Type::UnknownArray { .. } => "unknown-length array",
        Type::FixedArray { .. } => "fixed array",
        Type::Option(_) => "option",
        Type::ErrorUnion { .. } => "error union",
        Type::Atomic(_) => "atomic",
        Type::Pointer { .. } => "pointer",
        Type::Proc { .. } => "proc",
        Type::DynamicProtocol(_) => "dynamic protocol",
        Type::Aggregate(_) => "struct",
        Type::Flags { .. } => "flags",
        Type::Module(_) => "module",
        Type::ConstInt => "untyped int",
        Type::ConstFloat => "untyped float",
        Type::Unit => "unit",
        Type::Unknown => "_",
    }
}
