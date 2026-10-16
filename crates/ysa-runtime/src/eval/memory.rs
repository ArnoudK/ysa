//! Memory-copy and fill evaluation.
pub(super) use super::slices::{require_slice_value, runtime_usize};
use crate::state::RuntimeState;
use crate::types::{RuntimeError, RuntimeValue};
use ysa_diagnostics::Span;
use ysa_mir::MirModule;
use ysa_sema::Type;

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
    let dst_region = crate::sequence::region(module, &dst.pointer, state)?;
    let src_region = crate::sequence::region(module, &src.pointer, state)?;
    if dst_region.overlaps(&src_region, count) {
        return Err(RuntimeError::message(
            "@memCopy does not allow overlapping slices",
            module.source_path.clone(),
            Some(span),
        ));
    }
    for index in 0..count {
        let source = src_region.element(index)?;
        let value = crate::place::eval_pointer(
            module,
            &source,
            state,
            module.source_path.clone(),
            Some(span),
        )?;
        let target = dst_region.element(index)?;
        crate::place::assign_pointer(
            module,
            &target,
            value,
            state,
            module.source_path.clone(),
            Some(span),
        )?;
    }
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
    let region = crate::sequence::region(module, &dst.pointer, state)?;
    for index in 0..dst.len {
        let target = region.element(index)?;
        crate::place::assign_pointer(
            module,
            &target,
            value.clone(),
            state,
            module.source_path.clone(),
            Some(span),
        )?;
    }
    Ok(RuntimeValue::Unit)
}

pub(crate) fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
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
