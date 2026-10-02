//! Atomic discriminants shared by mutators and concurrent heap tracers.

use inkwell::{
    AtomicOrdering,
    builder::Builder,
    types::IntType,
    values::{BasicValue, IntValue, PointerValue},
};

use super::{BackendError, ModuleLowerer};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn load_trace_tag(
        &self,
        builder: &Builder<'ctx>,
        pointer: PointerValue<'ctx>,
        ty: IntType<'ctx>,
    ) -> Result<IntValue<'ctx>, BackendError> {
        // LLVM cannot atomically access i1. Boolean fields occupy one ABI byte.
        let storage_ty = if ty.get_bit_width() == 1 {
            self.context.i8_type()
        } else {
            ty
        };
        let value = builder
            .build_load(storage_ty, pointer, "trace_tag_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        value
            .as_instruction_value()
            .ok_or_else(|| BackendError::Llvm("trace tag load is not an instruction".into()))?
            .set_atomic_ordering(AtomicOrdering::Acquire)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_int_cast(value.into_int_value(), ty, "trace_tag")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    pub(super) fn store_trace_tag(
        &self,
        builder: &Builder<'ctx>,
        pointer: PointerValue<'ctx>,
        value: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let value = if value.get_type().get_bit_width() == 1 {
            builder
                .build_int_z_extend(value, self.context.i8_type(), "trace_tag_byte")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else {
            value
        };
        builder
            .build_store(pointer, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .set_atomic_ordering(AtomicOrdering::Release)
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }
}
