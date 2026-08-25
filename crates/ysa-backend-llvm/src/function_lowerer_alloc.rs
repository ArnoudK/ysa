use inkwell::{
    IntPredicate,
    types::{AnyType, BasicTypeEnum},
    values::{BasicValueEnum, IntValue, PointerValue},
};
use ysa_mir::{Constant, Operand, SourceInfo};
use ysa_sema::{AllocatorKind, Type};

use super::{
    BackendError, FunctionLowerer, allocator_tag, display_type, mem_copy_slice_types_compatible,
    operand_type, type_contains_gc_trace_edges,
};

struct ReallocLayout<'ctx> {
    old_ptr: PointerValue<'ctx>,
    old_size: IntValue<'ctx>,
    new_size: IntValue<'ctx>,
    element_align: IntValue<'ctx>,
    new_count: IntValue<'ctx>,
}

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
        if type_contains_gc_trace_edges(element, self.module.mir) {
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
        let value = self.lower_operand_with_type(value, Some(element))?;
        let traced = type_contains_gc_trace_edges(element, self.module.mir);

        if !traced && element_size == 1 {
            return self.lower_byte_mem_set(dst_ptr, element_align, value, dst_len);
        }
        let alloca = if traced {
            None
        } else {
            let alloca = self
                .builder
                .build_alloca(element_ty, "memset_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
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
        Ok(self.context().bool_type().const_zero().into())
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

    pub(super) fn lower_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match result_ty {
            Type::Pointer {
                gc_managed: true, ..
            }
            | Type::Slice {
                gc_managed: true, ..
            } => self.lower_gc_alloc(allocator_value, result_ty, element_ty, count),
            Type::Pointer {
                gc_managed: false, ..
            }
            | Type::Slice {
                gc_managed: false, ..
            } => self.lower_non_gc_alloc(allocator_value, result_ty, element_ty, count),
            _ => Err(BackendError::InvalidMir(format!(
                "allocation requires pointer or slice result, got `{}`",
                display_type(result_ty)
            ))),
        }
    }

    pub(super) fn lower_collect(
        &mut self,
        gc: &Operand,
        source: &SourceInfo,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let function = self
            .module
            .symbol_function_values
            .get("ysa_gc_collect")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_collect`".to_string())
            })?;
        let gc_value = self
            .lower_operand_with_type(gc, Some(&Type::Gc))?
            .into_struct_value();
        let gc_allocator = self
            .builder
            .build_extract_value(gc_value, 1, "gc_state")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let call = self
            .builder
            .build_call(function, &[gc_allocator.into()], "gc_collect")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.module
            .annotate_safepoint_callsite(call, self.function, source, "ysa_gc_collect");
        call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir(
                "native lowering for `gc.collect()` did not produce a value".to_string(),
            )
        })
    }

    pub(super) fn lower_free(
        &mut self,
        allocator_value: &Operand,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        self.assert_allocator_matches(allocator_value, AllocatorKind::C)?;
        let free = self
            .module
            .symbol_function_values
            .get(if self.module.kernel_allocators {
                "ysa_kernel_free"
            } else {
                "free"
            })
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `free`".to_string())
            })?;
        let value_ty = operand_type(self.function, value, self.module.mir)?;
        let ptr = match value_ty {
            Type::Pointer {
                gc_managed: false, ..
            } => self
                .lower_operand_with_type(value, Some(&value_ty))?
                .into_pointer_value(),
            Type::Slice {
                gc_managed: false, ..
            } => {
                let slice = self
                    .lower_operand_with_type(value, Some(&value_ty))?
                    .into_struct_value();
                self.builder
                    .build_extract_value(slice, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_pointer_value()
            }
            _ => {
                return Err(BackendError::InvalidMir(
                    "allocator.free requires a raw pointer or slice operand".to_string(),
                ));
            }
        };
        let _ = self
            .builder
            .build_call(free, &[ptr.into()], "free")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().struct_type(&[], false).get_undef().into())
    }

    pub(super) fn lower_realloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        value: &Operand,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Type::Slice { element, .. } = result_ty else {
            return Err(BackendError::InvalidMir(
                "allocator.realloc requires a slice result type".to_string(),
            ));
        };
        let usize_ty = self.module.pointer_sized_int_type()?;
        let new_count = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let slice = self
            .lower_operand_with_type(value, Some(result_ty))?
            .into_struct_value();
        let old_count = self
            .builder
            .build_extract_value(slice, 0, "slice_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let old_ptr = self
            .builder
            .build_extract_value(slice, 1, "slice_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let element_basic_ty = self.module.lower_basic_type(element)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = usize_ty.const_int(
            u64::from(
                self.module
                    .target_data
                    .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
            ),
            false,
        );
        let old_size = self
            .builder
            .build_int_mul(old_count, element_size, "realloc_old_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let new_size = self
            .builder
            .build_int_mul(new_count, element_size, "realloc_new_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let new_ptr = match result_ty {
            Type::Slice {
                gc_managed: true, ..
            } => self.lower_gc_realloc_ptr(
                allocator_value,
                element,
                &ReallocLayout {
                    old_ptr,
                    old_size,
                    new_size,
                    element_align,
                    new_count,
                },
            )?,
            Type::Slice {
                gc_managed: false, ..
            } => self.lower_c_realloc_ptr(
                allocator_value,
                old_ptr,
                old_size,
                new_size,
                element_align,
            )?,
            _ => {
                return Err(BackendError::InvalidMir(
                    "allocator.realloc requires a slice result type".to_string(),
                ));
            }
        };
        let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
        let mut new_slice = slice_ty.get_undef();
        new_slice = self
            .builder
            .build_insert_value(new_slice, new_count, 0, "slice_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        new_slice = self
            .builder
            .build_insert_value(new_slice, new_ptr, 1, "slice_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(new_slice.into())
    }

    fn lower_gc_realloc_ptr(
        &mut self,
        allocator: &Operand,
        element: &Type,
        layout: &ReallocLayout<'ctx>,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let realloc = self
            .module
            .symbol_function_values
            .get("ysa_gc_realloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_realloc`".to_string())
            })?;
        let trace = self.module.gc_trace_callback_ptr(element)?;
        let gc_allocator = self.lower_gc_allocator_state(allocator, AllocatorKind::Gc)?;
        self.builder
            .build_call(
                realloc,
                &[
                    gc_allocator.into(),
                    layout.old_ptr.into(),
                    layout.old_size.into(),
                    layout.new_size.into(),
                    layout.element_align.into(),
                    trace.into(),
                    layout.new_count.into(),
                ],
                "gc_realloc",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("ysa_gc_realloc did not produce a value".to_string())
            })
            .map(|value| value.into_pointer_value())
    }

    fn lower_c_realloc_ptr(
        &mut self,
        allocator: &Operand,
        old_ptr: PointerValue<'ctx>,
        old_size: IntValue<'ctx>,
        new_size: IntValue<'ctx>,
        element_align: IntValue<'ctx>,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        self.assert_allocator_matches(allocator, AllocatorKind::C)?;
        let realloc = self
            .module
            .symbol_function_values
            .get(if self.module.kernel_allocators {
                "ysa_kernel_realloc_raw"
            } else {
                "ysa_c_realloc_raw"
            })
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_c_realloc_raw`".to_string())
            })?;
        self.builder
            .build_call(
                realloc,
                &[
                    old_ptr.into(),
                    old_size.into(),
                    new_size.into(),
                    element_align.into(),
                ],
                "c_realloc",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("ysa_c_realloc_raw did not produce a value".to_string())
            })
            .map(|value| value.into_pointer_value())
    }

    fn lower_gc_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let gc_alloc = self
            .module
            .symbol_function_values
            .get("ysa_gc_alloc")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_alloc`".to_string())
            })?;
        let usize_ty = self.module.pointer_sized_int_type()?;
        let count_value = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let element_basic_ty = self.module.lower_basic_type(element_ty)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = usize_ty.const_int(
            u64::from(
                self.module
                    .target_data
                    .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
            ),
            false,
        );
        let trace = self.module.gc_trace_callback_ptr(element_ty)?;
        let gc_allocator = self.lower_gc_allocator_state(allocator_value, AllocatorKind::Gc)?;
        let total_size = self
            .builder
            .build_int_mul(count_value, element_size, "gc_alloc_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let call = self
            .builder
            .build_call(
                gc_alloc,
                &[
                    gc_allocator.into(),
                    total_size.into(),
                    element_align.into(),
                    trace.into(),
                    count_value.into(),
                ],
                "gc_alloc",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let ptr = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("ysa_gc_alloc did not produce a value".to_string())
            })?
            .into_pointer_value();
        match result_ty {
            Type::Pointer {
                gc_managed: true, ..
            } => Ok(ptr.into()),
            Type::Slice {
                gc_managed: true, ..
            } => {
                let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
                let mut slice = slice_ty.get_undef();
                slice = self
                    .builder
                    .build_insert_value(slice, count_value, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                slice = self
                    .builder
                    .build_insert_value(slice, ptr, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(slice.into())
            }
            Type::Pointer {
                gc_managed: false, ..
            }
            | Type::Slice {
                gc_managed: false, ..
            } => Err(BackendError::InvalidMir(
                "GC allocation cannot produce a raw pointer or slice".to_string(),
            )),
            other => Err(BackendError::InvalidMir(format!(
                "GC allocation requires pointer or slice result, got `{}`",
                display_type(other)
            ))),
        }
    }

    fn lower_non_gc_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if let Some(result) =
            self.lower_static_non_gc_alloc(allocator_value, result_ty, element_ty, count)
        {
            return result;
        }
        let allocator = self
            .lower_operand_with_type(allocator_value, Some(&Type::Allocator))?
            .into_struct_value();
        let kind = self
            .builder
            .build_extract_value(allocator, 0, "allocator_kind")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let c_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_c");
        let arena_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_arena");
        let stack_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_stack");
        let trap_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_bad_kind");
        let cont_block = self
            .context()
            .append_basic_block(self.llvm_function, "alloc_done");
        self.builder
            .build_switch(
                kind,
                trap_block,
                &[
                    (
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::C), false),
                        c_block,
                    ),
                    (
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::Arena), false),
                        arena_block,
                    ),
                    (
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(AllocatorKind::Stack), false),
                        stack_block,
                    ),
                ],
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(c_block);
        let c_value = self.lower_raw_alloc(result_ty, element_ty, count, false)?;
        let c_block_end = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("allocator C branch missing insertion block".to_string())
        })?;
        self.builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(arena_block);
        let arena_value = self.lower_raw_alloc(result_ty, element_ty, count, true)?;
        let arena_block_end = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("allocator arena branch missing insertion block".to_string())
        })?;
        self.builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(stack_block);
        let stack_value = self.lower_stack_alloc(result_ty, element_ty, count)?;
        let stack_block_end = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("allocator stack branch missing insertion block".to_string())
        })?;
        self.builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(trap_block);
        let trap = self.module.get_or_declare_trap();
        self.builder
            .build_call(trap, &[], "trap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(cont_block);
        let phi = self
            .builder
            .build_phi(self.module.lower_basic_type(result_ty)?, "alloc_result")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[
            (&c_value, c_block_end),
            (&arena_value, arena_block_end),
            (&stack_value, stack_block_end),
        ]);
        self.builder.position_at_end(cont_block);
        Ok(phi.as_basic_value())
    }

    fn lower_static_non_gc_alloc(
        &mut self,
        allocator_value: &Operand,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Option<Result<BasicValueEnum<'ctx>, BackendError>> {
        match allocator_value {
            Operand::Const(Constant::Allocator(AllocatorKind::C)) => {
                Some(self.lower_raw_alloc(result_ty, element_ty, count, false))
            }
            Operand::Const(Constant::Allocator(AllocatorKind::Arena)) => {
                Some(self.lower_raw_alloc(result_ty, element_ty, count, true))
            }
            Operand::Const(Constant::Allocator(AllocatorKind::Stack)) => {
                Some(self.lower_stack_alloc(result_ty, element_ty, count))
            }
            Operand::Const(Constant::Allocator(AllocatorKind::Gc)) => {
                Some(Err(BackendError::InvalidMir(
                    "GC allocator cannot lower through raw allocation".to_string(),
                )))
            }
            _ => None,
        }
    }

    fn lower_raw_alloc(
        &mut self,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
        arena: bool,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let usize_ty = self.module.pointer_sized_int_type()?;
        let count_value = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let element_basic_ty = self.module.lower_basic_type(element_ty)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = usize_ty.const_int(
            u64::from(
                self.module
                    .target_data
                    .get_abi_alignment(&element_basic_ty.as_any_type_enum()),
            ),
            false,
        );
        let ptr = if arena {
            let arena_alloc = self
                .module
                .symbol_function_values
                .get(if self.module.kernel_allocators {
                    "ysa_kernel_arena_alloc_raw"
                } else {
                    "ysa_arena_alloc_raw"
                })
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "missing declared callee `ysa_arena_alloc_raw`".to_string(),
                    )
                })?;
            let total_size = self
                .builder
                .build_int_mul(count_value, element_size, "arena_alloc_size")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_call(
                    arena_alloc,
                    &[total_size.into(), element_align.into()],
                    "arena_alloc",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| {
                    BackendError::InvalidMir(
                        "ysa_arena_alloc_raw did not produce a value".to_string(),
                    )
                })?
                .into_pointer_value()
        } else {
            let calloc = self
                .module
                .symbol_function_values
                .get(if self.module.kernel_allocators {
                    "ysa_kernel_calloc_raw"
                } else {
                    "calloc"
                })
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir("missing declared callee `calloc`".to_string())
                })?;
            self.builder
                .build_call(calloc, &[count_value.into(), element_size.into()], "calloc")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| {
                    BackendError::InvalidMir("calloc did not produce a value".to_string())
                })?
                .into_pointer_value()
        };
        self.lower_raw_alloc_result(result_ty, count_value, ptr)
    }

    fn lower_raw_alloc_result(
        &self,
        result_ty: &Type,
        count: IntValue<'ctx>,
        ptr: PointerValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match result_ty {
            Type::Pointer {
                gc_managed: false, ..
            } => Ok(ptr.into()),
            Type::Slice {
                gc_managed: false, ..
            } => {
                let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
                let slice = self
                    .builder
                    .build_insert_value(slice_ty.get_undef(), count, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                let slice = self
                    .builder
                    .build_insert_value(slice, ptr, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(slice.into())
            }
            Type::Pointer {
                gc_managed: true, ..
            }
            | Type::Slice {
                gc_managed: true, ..
            } => Err(BackendError::InvalidMir(
                "raw allocation cannot produce a GC-managed pointer or slice".to_string(),
            )),
            other => Err(BackendError::InvalidMir(format!(
                "allocation requires pointer or slice result, got `{}`",
                display_type(other)
            ))),
        }
    }

    fn lower_stack_alloc(
        &mut self,
        result_ty: &Type,
        element_ty: &Type,
        count: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let usize_ty = self.module.pointer_sized_int_type()?;
        let count_value = self
            .lower_operand_with_llvm_type(count, usize_ty.into())?
            .into_int_value();
        let element_basic_ty = self.module.lower_basic_type(element_ty)?;
        let element_size_bytes = self
            .module
            .target_data
            .get_store_size(&element_basic_ty.as_any_type_enum());
        let element_size = usize_ty.const_int(element_size_bytes, false);
        let element_align = self
            .module
            .target_data
            .get_abi_alignment(&element_basic_ty.as_any_type_enum());
        let ptr = self
            .builder
            .build_array_alloca(element_basic_ty, count_value, "stack_alloc")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let total_size = self
            .builder
            .build_int_mul(count_value, element_size, "stack_alloc_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let zero = self.context().i8_type().const_zero();
        let _ = self
            .builder
            .build_memset(ptr, element_align, zero, total_size)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        match result_ty {
            Type::Pointer {
                gc_managed: false, ..
            } => Ok(ptr.into()),
            Type::Slice {
                gc_managed: false, ..
            } => {
                let slice_ty = self.module.lower_basic_type(result_ty)?.into_struct_type();
                let mut slice = slice_ty.get_undef();
                slice = self
                    .builder
                    .build_insert_value(slice, count_value, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                slice = self
                    .builder
                    .build_insert_value(slice, ptr, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(slice.into())
            }
            Type::Pointer {
                gc_managed: true, ..
            }
            | Type::Slice {
                gc_managed: true, ..
            } => Err(BackendError::InvalidMir(
                "stack allocation cannot produce a GC-managed pointer or slice".to_string(),
            )),
            other => Err(BackendError::InvalidMir(format!(
                "stack allocation requires pointer or slice result, got `{}`",
                display_type(other)
            ))),
        }
    }
}
