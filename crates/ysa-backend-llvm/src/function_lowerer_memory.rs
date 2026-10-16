use inkwell::{
    IntPredicate,
    types::{AnyType, BasicTypeEnum},
    values::{BasicValueEnum, IntValue, PointerValue},
};
use ysa_mir::Operand;
use ysa_sema::Type;

use super::{
    BackendError, FunctionLowerer, mem_copy_slice_types_compatible, operand_type,
    type_contains_gc_trace_edges,
};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_mem_copy(
        &mut self,
        dst: &Operand,
        src: &Operand,
        count: Option<&Operand>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let dst_ty = operand_type(self.function, dst, self.module.mir)?;
        let Type::Slice { element, .. } = &dst_ty else {
            return Err(BackendError::InvalidMir(
                "@memCopy destination must be a slice".to_string(),
            ));
        };
        let src_ty = operand_type(self.function, src, self.module.mir)?;
        if !mem_copy_slice_types_compatible(&dst_ty, &src_ty) {
            return Err(BackendError::InvalidMir(
                "@memCopy operands must have matching slice storage types".to_string(),
            ));
        }

        let dst_value = self
            .lower_operand_with_type(dst, Some(&dst_ty))?
            .into_struct_value();
        let src_value = self
            .lower_operand_with_type(src, Some(&src_ty))?
            .into_struct_value();
        let dst_len = self
            .builder
            .build_extract_value(dst_value, 0, "memcopy_dst_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let dst_ptr = self
            .builder
            .build_extract_value(dst_value, 1, "memcopy_dst_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let src_len = self
            .builder
            .build_extract_value(src_value, 0, "memcopy_src_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let src_ptr = self
            .builder
            .build_extract_value(src_value, 1, "memcopy_src_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();

        let count = match count {
            Some(count) => self
                .lower_operand_with_type(count, Some(&Type::U64))?
                .into_int_value(),
            None => src_len,
        };
        let src_too_short = self
            .builder
            .build_int_compare(IntPredicate::UGT, count, src_len, "memcopy_src_too_short")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(src_too_short, "@memCopy source too short")?;
        let dst_too_short = self
            .builder
            .build_int_compare(IntPredicate::UGT, count, dst_len, "memcopy_dst_too_short")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(dst_too_short, "@memCopy destination too short")?;
        let ptrs_equal = self
            .builder
            .build_int_compare(IntPredicate::EQ, dst_ptr, src_ptr, "memcopy_same_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let non_empty = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                count,
                count.get_type().const_zero(),
                "memcopy_non_empty",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overlaps = self
            .builder
            .build_and(ptrs_equal, non_empty, "memcopy_overlap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(overlaps, "@memCopy overlapping slices")?;

        let element_ty = self.module.lower_basic_type(element)?;
        let element_size = self
            .module
            .target_data
            .get_store_size(&element_ty.as_any_type_enum());
        let element_align = self
            .module
            .target_data
            .get_abi_alignment(&element_ty.as_any_type_enum());
        let element_size = count.get_type().const_int(element_size, false);
        let total_size = self
            .builder
            .build_int_mul(count, element_size, "memcopy_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if self.module.module_uses_gc() && type_contains_gc_trace_edges(element, self.module.mir) {
            self.lower_traced_mem_copy(element, element_ty, dst_ptr, src_ptr, count)?;
            return Ok(self.context().bool_type().const_zero().into());
        }
        self.builder
            .build_memcpy(dst_ptr, element_align, src_ptr, element_align, total_size)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().bool_type().const_zero().into())
    }

    fn lower_traced_mem_copy(
        &mut self,
        element: &Type,
        element_ty: BasicTypeEnum<'ctx>,
        dst_ptr: PointerValue<'ctx>,
        src_ptr: PointerValue<'ctx>,
        count: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let loop_block = self
            .context()
            .append_basic_block(self.llvm_function, "memcopy_loop");
        let body_block = self
            .context()
            .append_basic_block(self.llvm_function, "memcopy_body");
        let done_block = self
            .context()
            .append_basic_block(self.llvm_function, "memcopy_done");
        let preheader = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("@memCopy lowered without insertion block".into())
        })?;
        self.builder
            .build_unconditional_branch(loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(loop_block);
        let phi = self
            .builder
            .build_phi(count.get_type(), "memcopy_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[(&count.get_type().const_zero(), preheader)]);
        let index = phi.as_basic_value().into_int_value();
        let has_more = self
            .builder
            .build_int_compare(IntPredicate::ULT, index, count, "memcopy_has_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_conditional_branch(has_more, body_block, done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(body_block);
        // SAFETY: the caller emitted explicit bounds checks for both slices.
        let src_element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, src_ptr, &[index], "memcopy_src_element")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        // SAFETY: the caller emitted explicit bounds checks for both slices.
        let dst_element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, dst_ptr, &[index], "memcopy_dst_element")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let element_value = self.load_value(src_element_ptr, element, "memcopy_element")?;
        self.store_value(dst_element_ptr, element, element_value)?;
        let next = self
            .builder
            .build_int_add(index, count.get_type().const_int(1, false), "memcopy_next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let body_end = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("@memCopy body missing insertion block".into())
        })?;
        self.builder
            .build_unconditional_branch(loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[(&next, body_end)]);
        self.builder.position_at_end(done_block);
        Ok(())
    }

    /// Fills a whole slice of one-byte elements with a single `llvm.memset`;
    /// this is the shape the system layer needs for buffer initialization.
    fn lower_byte_mem_set(
        &mut self,
        dst_ptr: PointerValue<'ctx>,
        align: u32,
        value: BasicValueEnum<'ctx>,
        len: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let byte_ty = self.module.context.i8_type();
        let byte = self
            .builder
            .build_int_truncate(value.into_int_value(), byte_ty, "memset_byte")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_memset(dst_ptr, align, byte, len)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().bool_type().const_zero().into())
    }

    pub(super) fn lower_mem_set(
        &mut self,
        dst: &Operand,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let dst_ty = operand_type(self.function, dst, self.module.mir)?;
        let Type::Slice { element, .. } = &dst_ty else {
            return Err(BackendError::InvalidMir(
                "@memSet destination must be a slice".to_string(),
            ));
        };
        let (dst_len, dst_ptr) = self.lower_mem_set_destination(dst, &dst_ty)?;
        let value = self.lower_operand_with_type(value, Some(element))?;
        self.fill_storage(dst_ptr, dst_len, element, value)?;
        Ok(self.context().bool_type().const_zero().into())
    }

    pub(super) fn lower_array_splat_into(
        &mut self,
        storage: PointerValue<'ctx>,
        ty: &Type,
        operand: &Operand,
    ) -> Result<(), BackendError> {
        let Type::FixedArray { element, len } = ty else {
            return Err(BackendError::InvalidMir(
                "array splat requires a fixed-array type".into(),
            ));
        };
        let value = self.lower_operand_with_type(operand, Some(element))?;
        let count = self.context().i64_type().const_int(*len, false);
        self.fill_storage(storage, count, element, value)
    }

    fn fill_storage(
        &mut self,
        dst_ptr: PointerValue<'ctx>,
        dst_len: IntValue<'ctx>,
        element: &Type,
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), BackendError> {
        let element_ty = self.module.lower_basic_type(element)?;
        let element_size = self
            .module
            .target_data
            .get_store_size(&element_ty.as_any_type_enum());
        let element_align = self
            .module
            .target_data
            .get_abi_alignment(&element_ty.as_any_type_enum());
        let element_size_value = dst_len.get_type().const_int(element_size, false);
        let traced = type_contains_gc_trace_edges(element, self.module.mir);

        if !traced && element_size == 1 {
            self.lower_byte_mem_set(dst_ptr, element_align, value, dst_len)?;
            return Ok(());
        }
        let alloca = if traced {
            None
        } else {
            let alloca = self.entry_alloca(element_ty, "memset_value")?;
            self.builder
                .build_store(alloca, value)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            Some(alloca)
        };

        let mut index = dst_len.get_type().const_zero();
        let loop_block = self
            .context()
            .append_basic_block(self.llvm_function, "memset_loop");
        let body_block = self
            .context()
            .append_basic_block(self.llvm_function, "memset_body");
        let done_block = self
            .context()
            .append_basic_block(self.llvm_function, "memset_done");
        let preheader = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("@memSet lowered without insertion block".into())
        })?;
        self.builder
            .build_unconditional_branch(loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(loop_block);
        let phi = self
            .builder
            .build_phi(dst_len.get_type(), "memset_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[(&index, preheader)]);
        index = phi.as_basic_value().into_int_value();
        let has_more = self
            .builder
            .build_int_compare(IntPredicate::ULT, index, dst_len, "memset_has_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_conditional_branch(has_more, body_block, done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(body_block);
        // SAFETY: `index < dst_len` is the loop condition.
        let dst_element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, dst_ptr, &[index], "memset_dst")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        if traced {
            self.store_value(dst_element_ptr, element, value)?;
        } else {
            self.builder
                .build_memcpy(
                    dst_element_ptr,
                    element_align,
                    alloca.ok_or_else(|| {
                        BackendError::InvalidMir("@memSet plain value storage is missing".into())
                    })?,
                    element_align,
                    element_size_value,
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        let next = self
            .builder
            .build_int_add(index, dst_len.get_type().const_int(1, false), "memset_next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let body_end = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("@memSet body missing insertion block".into())
        })?;
        self.builder
            .build_unconditional_branch(loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(loop_block);
        phi.add_incoming(&[(&next, body_end)]);
        self.builder.position_at_end(done_block);
        Ok(())
    }

    fn lower_mem_set_destination(
        &mut self,
        dst: &Operand,
        dst_ty: &Type,
    ) -> Result<(IntValue<'ctx>, PointerValue<'ctx>), BackendError> {
        let dst_value = self
            .lower_operand_with_type(dst, Some(dst_ty))?
            .into_struct_value();
        let len = self
            .builder
            .build_extract_value(dst_value, 0, "memset_dst_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let ptr = self
            .builder
            .build_extract_value(dst_value, 1, "memset_dst_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        Ok((len, ptr))
    }
}
