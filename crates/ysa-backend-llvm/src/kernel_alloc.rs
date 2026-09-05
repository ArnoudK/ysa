//! Kernel-direct allocator definitions for executables linked without libc.
//!
//! Kernel mode cannot link the libc-backed runtime archive, so the backend
//! emits the non-GC allocator entry points itself. Every allocation is one
//! anonymous `mmap` whose total mapped length is stored at the mapping start;
//! the payload begins sixteen bytes into the mapping, which keeps payloads
//! sixteen-byte aligned and lets `free` recover both the mapping base and its
//! length from the payload pointer alone, with no global state. Anonymous
//! mappings arrive zero-filled, which satisfies the zeroing contracts of the
//! C and arena allocator policies.

use inkwell::{IntPredicate, values::BasicMetadataValueEnum};

use super::{AddressSpace, BackendError, BinaryOp, Builder, ModuleLowerer, TargetArch, Type};

pub(crate) const KERNEL_REALLOC_SYMBOL: &str = "ysa_kernel_realloc_raw";
pub(crate) const KERNEL_FREE_SYMBOL: &str = "ysa_kernel_free";
pub(crate) const KERNEL_CALLOC_SYMBOL: &str = "ysa_kernel_calloc_raw";
pub(crate) const KERNEL_ARENA_SYMBOL: &str = "ysa_kernel_arena_alloc_raw";

const HEADER_BYTES: i64 = 16;
const PROT_READ_WRITE: u64 = 3;
const MAP_PRIVATE_ANONYMOUS: u64 = 0x22;
const MMAP_X86_64: u64 = 9;
const MMAP_AARCH64: u64 = 222;
const MUNMAP_X86_64: u64 = 11;
const MUNMAP_AARCH64: u64 = 215;

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Declares and defines every kernel-allocator symbol the module needs.
    pub(super) fn define_kernel_allocators(
        &mut self,
        define_runtime: bool,
    ) -> Result<(), BackendError> {
        if !self.kernel_allocators || !define_runtime {
            return Ok(());
        }
        self.define_kernel_mmap()?;
        self.define_kernel_munmap()?;
        let realloc = self.define_kernel_realloc()?;
        self.define_kernel_free()?;
        self.define_kernel_calloc(realloc)?;
        self.define_kernel_arena(realloc)?;
        self.define_kernel_memset()?;
        self.define_kernel_memcpy()?;
        self.define_kernel_memmove()?;
        self.define_kernel_memcmp()?;
        self.define_kernel_strlen_symbol()?;
        // GC optimization runs before statepoint rewriting. Keep syscall-backed allocator
        // assembly behind leaf calls so LLVM never tries to turn inline assembly into a
        // statepoint after inlining it into managed code.
        if self.module_uses_gc() {
            for symbol in [
                "ysa_kernel_mmap",
                "ysa_kernel_munmap",
                KERNEL_REALLOC_SYMBOL,
                KERNEL_FREE_SYMBOL,
                KERNEL_CALLOC_SYMBOL,
                KERNEL_ARENA_SYMBOL,
                "memset",
                "memcpy",
                "memmove",
                "memcmp",
                "strlen",
            ] {
                if let Some(function) = self.module.get_function(symbol) {
                    self.set_noinline_attribute(function);
                }
            }
        }
        Ok(())
    }

    /// Defines the libc `memset` symbol so LLVM's expansion of aggregate
    /// initialization resolves without libc.
    fn define_kernel_memset(&mut self) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let i32_ty = self.context.i32_type();
        let function = self.module.get_function("memset").unwrap_or_else(|| {
            self.module.add_function(
                "memset",
                pointer_ty.fn_type(&[pointer_ty.into(), i32_ty.into(), i64_ty.into()], false),
                None,
            )
        });
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let destination = params[0].into_pointer_value();
        let value = params[1].into_int_value();
        let count = params[2].into_int_value();

        let zero = i64_ty.const_zero();
        let one = i64_ty.const_int(1, false);
        let empty = builder
            .build_int_compare(IntPredicate::EQ, count, zero, "fill_empty")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let loop_block = self.context.append_basic_block(function, "fill_loop");
        let done_block = self.context.append_basic_block(function, "fill_done");
        builder
            .build_conditional_branch(empty, done_block, loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_block);
        let index = builder
            .build_phi(i64_ty, "index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&zero, entry)]);
        let current = index.as_basic_value().into_int_value();
        let slot = unsafe {
            builder
                .build_gep(self.context.i8_type(), destination, &[current], "slot")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let byte = builder
            .build_int_truncate(value, self.context.i8_type(), "byte")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(slot, byte)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let next = builder
            .build_int_add(current, one, "next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let keep_going = builder
            .build_int_compare(IntPredicate::ULT, next, count, "keep_going")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(keep_going, loop_block, done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&next, loop_block)]);

        builder.position_at_end(done_block);
        builder
            .build_return(Some(&destination))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_memcpy(&mut self) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let function = self.module.get_function("memcpy").unwrap_or_else(|| {
            self.module.add_function(
                "memcpy",
                pointer_ty.fn_type(
                    &[pointer_ty.into(), pointer_ty.into(), i64_ty.into()],
                    false,
                ),
                None,
            )
        });
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let destination = params[0].into_pointer_value();
        let source = params[1].into_pointer_value();
        let count = params[2].into_int_value();
        self.emit_byte_copy(function, &builder, entry, destination, source, count)?;
        builder
            .build_return(Some(&destination))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "defines both overlap-safe copy directions in one LLVM function"
    )]
    fn define_kernel_memmove(&mut self) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let i8_ty = self.context.i8_type();
        let function = self.module.get_function("memmove").unwrap_or_else(|| {
            self.module.add_function(
                "memmove",
                pointer_ty.fn_type(
                    &[pointer_ty.into(), pointer_ty.into(), i64_ty.into()],
                    false,
                ),
                None,
            )
        });
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let entry = self.context.append_basic_block(function, "entry");
        let choose = self.context.append_basic_block(function, "move_choose");
        let forward = self.context.append_basic_block(function, "move_forward");
        let reverse = self.context.append_basic_block(function, "move_reverse");
        let done = self.context.append_basic_block(function, "move_done");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let destination = params[0].into_pointer_value();
        let source = params[1].into_pointer_value();
        let count = params[2].into_int_value();
        let zero = i64_ty.const_zero();
        let one = i64_ty.const_int(1, false);
        let empty = builder
            .build_int_compare(IntPredicate::EQ, count, zero, "move_empty")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(empty, done, choose)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(choose);
        let destination_bits = builder
            .build_ptr_to_int(destination, i64_ty, "move_destination_bits")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let source_bits = builder
            .build_ptr_to_int(source, i64_ty, "move_source_bits")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let copy_forward = builder
            .build_int_compare(
                IntPredicate::ULE,
                destination_bits,
                source_bits,
                "move_copy_forward",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(copy_forward, forward, reverse)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(forward);
        let index = builder
            .build_phi(i64_ty, "move_forward_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&zero, choose)]);
        let current = index.as_basic_value().into_int_value();
        let source_slot = unsafe {
            builder
                .build_gep(i8_ty, source, &[current], "move_forward_source")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let byte = builder
            .build_load(i8_ty, source_slot, "move_forward_byte")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let destination_slot = unsafe {
            builder
                .build_gep(i8_ty, destination, &[current], "move_forward_destination")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        builder
            .build_store(destination_slot, byte)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let next = builder
            .build_int_add(current, one, "move_forward_next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let forward_more = builder
            .build_int_compare(IntPredicate::ULT, next, count, "move_forward_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(forward_more, forward, done)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&next, forward)]);

        builder.position_at_end(reverse);
        let remaining = builder
            .build_phi(i64_ty, "move_reverse_remaining")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        remaining.add_incoming(&[(&count, choose)]);
        let reverse_index = builder
            .build_int_sub(
                remaining.as_basic_value().into_int_value(),
                one,
                "move_reverse_index",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let reverse_source = unsafe {
            builder
                .build_gep(i8_ty, source, &[reverse_index], "move_reverse_source")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let reverse_byte = builder
            .build_load(i8_ty, reverse_source, "move_reverse_byte")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let reverse_destination = unsafe {
            builder
                .build_gep(
                    i8_ty,
                    destination,
                    &[reverse_index],
                    "move_reverse_destination",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        builder
            .build_store(reverse_destination, reverse_byte)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let reverse_more = builder
            .build_int_compare(IntPredicate::NE, reverse_index, zero, "move_reverse_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(reverse_more, reverse, done)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        remaining.add_incoming(&[(&reverse_index, reverse)]);

        builder.position_at_end(done);
        builder
            .build_return(Some(&destination))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_memcmp(&mut self) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let i32_ty = self.context.i32_type();
        let i8_ty = self.context.i8_type();
        let function = self.module.get_function("memcmp").unwrap_or_else(|| {
            self.module.add_function(
                "memcmp",
                i32_ty.fn_type(
                    &[pointer_ty.into(), pointer_ty.into(), i64_ty.into()],
                    false,
                ),
                None,
            )
        });
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let entry = self.context.append_basic_block(function, "entry");
        let compare = self.context.append_basic_block(function, "compare");
        let equal_byte = self.context.append_basic_block(function, "equal_byte");
        let different = self.context.append_basic_block(function, "different");
        let equal = self.context.append_basic_block(function, "equal");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let left = params[0].into_pointer_value();
        let right = params[1].into_pointer_value();
        let count = params[2].into_int_value();
        let zero = i64_ty.const_zero();
        let one = i64_ty.const_int(1, false);
        let empty = builder
            .build_int_compare(IntPredicate::EQ, count, zero, "compare_empty")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(empty, equal, compare)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(compare);
        let index = builder
            .build_phi(i64_ty, "compare_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&zero, entry)]);
        let current = index.as_basic_value().into_int_value();
        let left_slot = unsafe {
            builder
                .build_gep(i8_ty, left, &[current], "compare_left_slot")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let right_slot = unsafe {
            builder
                .build_gep(i8_ty, right, &[current], "compare_right_slot")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let left_byte = builder
            .build_load(i8_ty, left_slot, "compare_left")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let right_byte = builder
            .build_load(i8_ty, right_slot, "compare_right")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let differs = builder
            .build_int_compare(IntPredicate::NE, left_byte, right_byte, "compare_differs")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(differs, different, equal_byte)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(equal_byte);
        let next = builder
            .build_int_add(current, one, "compare_next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let complete = builder
            .build_int_compare(IntPredicate::EQ, next, count, "compare_complete")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(complete, equal, compare)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&next, equal_byte)]);

        builder.position_at_end(different);
        let left_wide = builder
            .build_int_z_extend(left_byte, i32_ty, "compare_left_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let right_wide = builder
            .build_int_z_extend(right_byte, i32_ty, "compare_right_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let difference = builder
            .build_int_sub(left_wide, right_wide, "compare_difference")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_return(Some(&difference))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(equal);
        builder
            .build_return(Some(&i32_ty.const_zero()))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_strlen_symbol(&mut self) -> Result<(), BackendError> {
        let helper = self.define_kernel_strlen()?;
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let function = self.module.get_function("strlen").unwrap_or_else(|| {
            self.module
                .add_function("strlen", i64_ty.fn_type(&[pointer_ty.into()], false), None)
        });
        if function.count_basic_blocks() != 0 {
            return Ok(());
        }
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let value = function
            .get_first_param()
            .ok_or_else(|| BackendError::InvalidMir("strlen is missing its input".into()))?;
        let call = builder
            .build_call(helper, &[value.into()], "strlen_result")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| BackendError::InvalidMir("kernel strlen produced no value".into()))?;
        builder
            .build_return(Some(&result))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_realloc(&mut self) -> Result<FunctionValue<'ctx>, BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let usize_ty = self.pointer_sized_int_type()?;
        let function = self
            .module
            .get_function(KERNEL_REALLOC_SYMBOL)
            .unwrap_or_else(|| {
                self.module.add_function(
                    KERNEL_REALLOC_SYMBOL,
                    pointer_ty.fn_type(
                        &[
                            pointer_ty.into(),
                            usize_ty.into(),
                            usize_ty.into(),
                            usize_ty.into(),
                        ],
                        false,
                    ),
                    None,
                )
            });
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let old_pointer = params[0].into_pointer_value();
        let old_size = params[1].into_int_value();
        let new_size = params[2].into_int_value();

        let requested = builder
            .build_select(
                builder
                    .build_int_compare(
                        IntPredicate::EQ,
                        new_size,
                        new_size.get_type().const_zero(),
                        "is_zero",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                i64_ty.const_int(1, false),
                builder
                    .build_int_z_extend_or_bit_cast(new_size, i64_ty, "requested")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                "requested",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let (total, failure_block) = self.checked_mapping_length(function, &builder, requested)?;

        let mapping = self.call_kernel_mmap(&builder, total)?;
        let failed = builder
            .build_int_compare(
                IntPredicate::SLT,
                mapping,
                i64_ty.const_zero(),
                "mapping_failed",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let have_region_block = self.context.append_basic_block(function, "have_region");
        builder
            .build_conditional_branch(failed, failure_block, have_region_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(have_region_block);
        let region = builder
            .build_int_to_ptr(mapping, pointer_ty, "region")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.store_region_length(&builder, region, total)?;
        let new_payload = self.offset_pointer(&builder, region, HEADER_BYTES, "new_payload")?;

        let old_is_null = builder
            .build_int_compare(
                IntPredicate::EQ,
                builder
                    .build_ptr_to_int(old_pointer, i64_ty, "old_bits")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                i64_ty.const_zero(),
                "old_is_null",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let done_block = self.context.append_basic_block(function, "done");
        let new_size_wide = builder
            .build_int_z_extend_or_bit_cast(new_size, i64_ty, "new_size_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.copy_and_release_previous(
            function,
            &builder,
            old_is_null,
            new_payload,
            old_pointer,
            old_size,
            new_size_wide,
            done_block,
        )?;

        builder.position_at_end(done_block);
        builder
            .build_return(Some(&new_payload))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(function)
    }

    /// Rejects allocation sizes that cannot include the private header, then
    /// positions `builder` in the block where the checked addition is valid.
    fn checked_mapping_length(
        &self,
        function: FunctionValue<'ctx>,
        builder: &Builder<'ctx>,
        requested: IntValue<'ctx>,
    ) -> Result<(IntValue<'ctx>, inkwell::basic_block::BasicBlock<'ctx>), BackendError> {
        let i64_ty = self.context.i64_type();
        let allocation_block = self.context.append_basic_block(function, "allocate");
        let failure_block = self
            .context
            .append_basic_block(function, "allocation_failed");
        let too_large = builder
            .build_int_compare(
                IntPredicate::UGT,
                requested,
                i64_ty.const_int(u64::MAX - HEADER_BYTES.cast_unsigned(), false),
                "request_too_large",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(too_large, failure_block, allocation_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(failure_block);
        builder
            .build_return(Some(
                &self.context.ptr_type(AddressSpace::default()).const_null(),
            ))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(allocation_block);
        let total = builder
            .build_int_add(
                requested,
                i64_ty.const_int(HEADER_BYTES.cast_unsigned(), false),
                "mapping_length",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok((total, failure_block))
    }

    fn define_kernel_free(&mut self) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let function = self
            .module
            .get_function(KERNEL_FREE_SYMBOL)
            .unwrap_or_else(|| {
                self.module.add_function(
                    KERNEL_FREE_SYMBOL,
                    self.context
                        .void_type()
                        .fn_type(&[pointer_ty.into()], false),
                    None,
                )
            });
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let payload = params[0].into_pointer_value();
        let is_null = builder
            .build_int_compare(
                IntPredicate::EQ,
                builder
                    .build_ptr_to_int(payload, self.context.i64_type(), "bits")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                self.context.i64_type().const_zero(),
                "is_null",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let release_block = self.context.append_basic_block(function, "release");
        let done_block = self.context.append_basic_block(function, "done");
        builder
            .build_conditional_branch(is_null, done_block, release_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(release_block);
        let total = self.load_region_length(&builder, payload)?;
        let base = self.offset_pointer(&builder, payload, 0 - HEADER_BYTES, "base")?;
        self.call_kernel_munmap(&builder, base, total)?;
        builder
            .build_unconditional_branch(done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(done_block);
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_calloc(&mut self, realloc: FunctionValue<'ctx>) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let usize_ty = self.pointer_sized_int_type()?;
        let function = self
            .module
            .get_function(KERNEL_CALLOC_SYMBOL)
            .unwrap_or_else(|| {
                self.module.add_function(
                    KERNEL_CALLOC_SYMBOL,
                    pointer_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false),
                    None,
                )
            });
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let count = params[0].into_int_value();
        let size = params[1].into_int_value();
        let multiply = self.get_or_declare_overflow_intrinsic(&Type::U64, BinaryOp::Mul)?;
        let checked = builder
            .build_call(multiply, &[count.into(), size.into()], "checked_size")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let checked = checked
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| {
                BackendError::InvalidMir("size multiplication produced no value".into())
            })?
            .into_struct_value();
        let bytes = builder
            .build_extract_value(checked, 0, "bytes")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let overflow = builder
            .build_extract_value(checked, 1, "size_overflow")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let allocate_block = self.context.append_basic_block(function, "allocate");
        let failure_block = self.context.append_basic_block(function, "size_overflow");
        builder
            .build_conditional_branch(overflow.into_int_value(), failure_block, allocate_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(failure_block);
        builder
            .build_return(Some(&pointer_ty.const_null()))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(allocate_block);
        let result = call_realloc_for_zeroed(
            &builder,
            realloc,
            bytes,
            i64_ty.const_int(HEADER_BYTES.cast_unsigned(), false),
            self.context.ptr_type(AddressSpace::default()),
        )?;
        builder
            .build_return(Some(&result))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_arena(&mut self, realloc: FunctionValue<'ctx>) -> Result<(), BackendError> {
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let usize_ty = self.pointer_sized_int_type()?;
        let function = self
            .module
            .get_function(KERNEL_ARENA_SYMBOL)
            .unwrap_or_else(|| {
                self.module.add_function(
                    KERNEL_ARENA_SYMBOL,
                    pointer_ty.fn_type(&[usize_ty.into(), usize_ty.into()], false),
                    None,
                )
            });
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let size = params[0].into_int_value();
        let align = params[1].into_int_value();
        let wide_size = builder
            .build_int_z_extend_or_bit_cast(size, i64_ty, "size_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wide_align = builder
            .build_int_z_extend_or_bit_cast(align, i64_ty, "align_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result = call_realloc_for_zeroed(
            &builder,
            realloc,
            wide_size,
            wide_align,
            self.context.ptr_type(AddressSpace::default()),
        )?;
        builder
            .build_return(Some(&result))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_mmap(&mut self) -> Result<(), BackendError> {
        if self.module.get_function("ysa_kernel_mmap").is_some() {
            return Ok(());
        }
        let i64_ty = self.context.i64_type();
        let function = self.module.add_function(
            "ysa_kernel_mmap",
            i64_ty.fn_type(&[i64_ty.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let length = params[0].into_int_value();
        let zero = i64_ty.const_zero();
        let negative_one = negative_one(i64_ty);
        let number = match self.target.arch() {
            TargetArch::X86_64 => MMAP_X86_64,
            TargetArch::Aarch64 => MMAP_AARCH64,
            TargetArch::None => {
                return Err(BackendError::Unsupported(
                    "kernel allocators require a native target".to_string(),
                ));
            }
        };
        let asm_fn = match self.target.arch() {
            TargetArch::X86_64 => self.build_mmap_asm_x86_64(i64_ty),
            TargetArch::Aarch64 => self.build_mmap_asm_aarch64(i64_ty),
            TargetArch::None => {
                return Err(BackendError::Unsupported(
                    "kernel allocators require a native target".to_string(),
                ));
            }
        };
        let prot = i64_ty.const_int(PROT_READ_WRITE, false);
        let flags = i64_ty.const_int(MAP_PRIVATE_ANONYMOUS, false);
        let number_value = i64_ty.const_int(number, false);
        // Both architectures take (hint, length, prot, flags, fd, offset, nr).
        let arguments: Vec<BasicMetadataValueEnum<'_>> = vec![
            zero.into(),
            length.into(),
            prot.into(),
            flags.into(),
            negative_one.into(),
            zero.into(),
            number_value.into(),
        ];
        let argument_types: Vec<BasicMetadataTypeEnum<'_>> = vec![i64_ty.into(); arguments.len()];
        let call = builder
            .build_indirect_call(
                i64_ty.fn_type(&argument_types, false),
                asm_fn,
                &arguments,
                "mmap",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let value = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| BackendError::InvalidMir("kernel mmap produced no value".into()))?;
        builder
            .build_return(Some(&value))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn define_kernel_munmap(&mut self) -> Result<(), BackendError> {
        if self.module.get_function("ysa_kernel_munmap").is_some() {
            return Ok(());
        }
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let function = self.module.add_function(
            "ysa_kernel_munmap",
            self.context
                .void_type()
                .fn_type(&[pointer_ty.into(), i64_ty.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let address = params[0].into_pointer_value();
        let length = params[1].into_int_value();
        let address_bits = builder
            .build_ptr_to_int(address, i64_ty, "address_bits")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let number = match self.target.arch() {
            TargetArch::X86_64 => MUNMAP_X86_64,
            TargetArch::Aarch64 => MUNMAP_AARCH64,
            TargetArch::None => {
                return Err(BackendError::Unsupported(
                    "kernel allocators require a native target".to_string(),
                ));
            }
        };
        let asm_fn = match self.target.arch() {
            TargetArch::X86_64 => self.context.create_inline_asm(
                self.context
                    .void_type()
                    .fn_type(&[i64_ty.into(), i64_ty.into(), i64_ty.into()], false),
                "movq $2, %rax\n\tsyscall".to_string(),
                "{rdi},{rsi},r,~{rax},~{rcx},~{r11},~{memory}".to_string(),
                true,
                false,
                None,
                false,
            ),
            TargetArch::Aarch64 => self.context.create_inline_asm(
                self.context
                    .void_type()
                    .fn_type(&[i64_ty.into(), i64_ty.into(), i64_ty.into()], false),
                "svc #0".to_string(),
                "{x0},{x1},{x8},~{memory}".to_string(),
                true,
                false,
                None,
                false,
            ),
            TargetArch::None => unreachable!(),
        };
        let arguments: Vec<BasicMetadataValueEnum<'_>> = vec![
            address_bits.into(),
            length.into(),
            i64_ty.const_int(number, false).into(),
        ];
        let argument_types: Vec<BasicMetadataTypeEnum<'_>> = vec![i64_ty.into(); 3];
        builder
            .build_indirect_call(
                self.context.void_type().fn_type(&argument_types, false),
                asm_fn,
                &arguments,
                "munmap",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn call_kernel_mmap(
        &self,
        builder: &Builder<'ctx>,
        length: IntValue<'ctx>,
    ) -> Result<IntValue<'ctx>, BackendError> {
        let mmap = self
            .module
            .get_function("ysa_kernel_mmap")
            .ok_or_else(|| BackendError::InvalidMir("missing kernel mmap".into()))?;
        let call = builder
            .build_call(mmap, &[length.into()], "mapping")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        call.try_as_basic_value()
            .basic()
            .map(|value| value.into_int_value())
            .ok_or_else(|| BackendError::InvalidMir("kernel mmap produced no value".into()))
    }

    fn call_kernel_munmap(
        &self,
        builder: &Builder<'ctx>,
        base: PointerValue<'ctx>,
        total: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let munmap = self
            .module
            .get_function("ysa_kernel_munmap")
            .ok_or_else(|| BackendError::InvalidMir("missing kernel munmap".into()))?;
        builder
            .build_call(munmap, &[base.into(), total.into()], "release")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn store_region_length(
        &self,
        builder: &Builder<'ctx>,
        region: PointerValue<'ctx>,
        total: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let slot = self.offset_pointer(builder, region, 0, "length_slot")?;
        builder
            .build_store(slot, total)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn load_region_length(
        &self,
        builder: &Builder<'ctx>,
        payload: PointerValue<'ctx>,
    ) -> Result<IntValue<'ctx>, BackendError> {
        let base = self.offset_pointer(builder, payload, 0 - HEADER_BYTES, "region_base")?;
        builder
            .build_load(self.context.i64_type(), base, "total")
            .map(|value| value.into_int_value())
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn offset_pointer(
        &self,
        builder: &Builder<'ctx>,
        pointer: PointerValue<'ctx>,
        offset: i64,
        name: &str,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let i64_ty = self.context.i64_type();
        let bits = builder
            .build_ptr_to_int(pointer, i64_ty, &format!("{name}_bits"))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let offset_bits = if offset >= 0 {
            builder
                .build_int_add(bits, i64_ty.const_int(offset.cast_unsigned(), false), name)
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else {
            builder
                .build_int_sub(bits, i64_ty.const_int(offset.unsigned_abs(), false), name)
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        builder
            .build_int_to_ptr(
                offset_bits,
                self.context.ptr_type(AddressSpace::default()),
                name,
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    fn build_mmap_asm_x86_64(&self, i64_ty: inkwell::types::IntType<'ctx>) -> PointerValue<'ctx> {
        self.context.create_inline_asm(
            i64_ty.fn_type(
                &[
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                ],
                false,
            ),
            "movq $7, %rax\n\tsyscall".to_string(),
            "=rax,{rdi},{rsi},{rdx},{r10},{r8},{r9},r,~{rcx},~{r11},~{memory}".to_string(),
            true,
            false,
            None,
            false,
        )
    }

    fn build_mmap_asm_aarch64(&self, i64_ty: inkwell::types::IntType<'ctx>) -> PointerValue<'ctx> {
        // Operands: $0 result, $1 address hint (always zero), $2..$6 the five
        // remaining mmap arguments, $7 the syscall number. The hint travels
        // through x6 and moves into x0 explicitly so the kernel never sees an
        // uninitialized address.
        self.context.create_inline_asm(
            i64_ty.fn_type(
                &[
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                ],
                false,
            ),
            "mov x0, $1\n\tsvc #0\n\tmov $0, x0".to_string(),
            "=r,{x6},{x1},{x2},{x3},{x4},{x5},{x8},~{x0},~{memory}".to_string(),
            true,
            false,
            None,
            false,
        )
    }

    /// Expands a byte-for-byte copy loop so kernel mode never needs a libc
    /// `memcpy` symbol.
    fn emit_byte_copy(
        &self,
        function: FunctionValue<'ctx>,
        builder: &Builder<'ctx>,
        preheader: inkwell::basic_block::BasicBlock<'ctx>,
        destination: PointerValue<'ctx>,
        source: PointerValue<'ctx>,
        byte_count: IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let i8_ty = self.context.i8_type();
        let i64_ty = self.context.i64_type();
        let zero = i64_ty.const_zero();
        let count_is_zero = builder
            .build_int_compare(IntPredicate::EQ, byte_count, zero, "copy_empty")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let loop_block = self.context.append_basic_block(function, "copy_loop");
        let done_block = self.context.append_basic_block(function, "copy_done");
        builder
            .build_conditional_branch(count_is_zero, done_block, loop_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_block);
        let index = builder
            .build_phi(i64_ty, "index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&zero, preheader)]);
        let current = index.as_basic_value().into_int_value();
        let source_slot = unsafe {
            builder
                .build_gep(i8_ty, source, &[current], "src_slot")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let loaded = builder
            .build_load(i8_ty, source_slot, "byte")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let destination_slot = unsafe {
            builder
                .build_gep(i8_ty, destination, &[current], "dst_slot")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        builder
            .build_store(destination_slot, loaded)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let next = builder
            .build_int_add(current, i64_ty.const_int(1, false), "next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let keep_going = builder
            .build_int_compare(IntPredicate::ULT, next, byte_count, "keep_going")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(keep_going, loop_block, done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&next, loop_block)]);
        builder.position_at_end(done_block);
        Ok(())
    }
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Copies the shared prefix of the previous mapping into the new one and
    /// releases the previous mapping; branches to `done_block` afterwards.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors one IR region transition"
    )]
    fn copy_and_release_previous(
        &self,
        function: FunctionValue<'ctx>,
        builder: &Builder<'ctx>,
        old_is_null: IntValue<'ctx>,
        new_payload: PointerValue<'ctx>,
        old_pointer: PointerValue<'ctx>,
        old_size: IntValue<'ctx>,
        new_size: IntValue<'ctx>,
        done_block: inkwell::basic_block::BasicBlock<'ctx>,
    ) -> Result<(), BackendError> {
        let i64_ty = self.context.i64_type();
        let copy_block = self.context.append_basic_block(function, "copy_old");
        builder
            .build_conditional_branch(old_is_null, done_block, copy_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(copy_block);
        let old_total = self.load_region_length(builder, old_pointer)?;
        let old_size_wide = builder
            .build_int_z_extend_or_bit_cast(old_size, i64_ty, "old_size_wide")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let keep = builder
            .build_select(
                builder
                    .build_int_compare(IntPredicate::ULT, old_size_wide, new_size, "old_fits")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?,
                old_size_wide,
                new_size,
                "keep",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let preheader = builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("byte copy requires a positioned builder".into())
        })?;
        self.emit_byte_copy(function, builder, preheader, new_payload, old_pointer, keep)?;
        let old_base = self.offset_pointer(builder, old_pointer, -HEADER_BYTES, "old_base")?;
        self.call_kernel_munmap(builder, old_base, old_total)?;
        builder
            .build_unconditional_branch(done_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}

fn call_realloc_for_zeroed<'ctx>(
    builder: &Builder<'ctx>,
    realloc: FunctionValue<'ctx>,
    bytes: IntValue<'ctx>,
    align: IntValue<'ctx>,
    pointer_ty: inkwell::types::PointerType<'ctx>,
) -> Result<inkwell::values::BasicValueEnum<'ctx>, BackendError> {
    let null_pointer = pointer_ty.const_null();
    let i64_ty = bytes.get_type();
    let result = builder
        .build_call(
            realloc,
            &[
                null_pointer.into(),
                i64_ty.const_zero().into(),
                bytes.into(),
                align.into(),
            ],
            "zeroed",
        )
        .map_err(|error| BackendError::Llvm(error.to_string()))?;
    result
        .try_as_basic_value()
        .basic()
        .ok_or_else(|| BackendError::InvalidMir("kernel allocator produced no value".into()))
}

fn negative_one(i64_ty: inkwell::types::IntType<'_>) -> inkwell::values::IntValue<'_> {
    i64_ty.const_int(u64::MAX, false)
}

use inkwell::{
    types::BasicMetadataTypeEnum,
    values::{FunctionValue, IntValue, PointerValue},
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Terminates the process through the `exit_group` syscall; never returns.
    pub(super) fn call_exit_group(
        &self,
        builder: &Builder<'ctx>,
        status: inkwell::values::IntValue<'ctx>,
    ) -> Result<(), BackendError> {
        let i64_ty = self.context.i64_type();
        let (number, template, constraints) = match self.target.arch() {
            TargetArch::X86_64 => (
                231u64,
                "syscall".to_string(),
                "{rax},{rdi},~{rcx},~{r11},~{memory}".to_string(),
            ),
            TargetArch::Aarch64 => (
                94u64,
                "svc #0".to_string(),
                "{x8},{x0},~{memory}".to_string(),
            ),
            TargetArch::None => {
                return Err(BackendError::Unsupported(
                    "kernel-direct startup requires a native target".to_string(),
                ));
            }
        };
        let argument_types: Vec<inkwell::types::BasicMetadataTypeEnum<'_>> =
            vec![i64_ty.into(), i64_ty.into()];
        let asm_fn = self.context.create_inline_asm(
            self.context.void_type().fn_type(&argument_types, false),
            template,
            constraints,
            true,
            false,
            None,
            false,
        );
        let arguments: [inkwell::values::BasicMetadataValueEnum<'_>; 2] =
            [i64_ty.const_int(number, false).into(), status.into()];
        builder
            .build_indirect_call(
                self.context.void_type().fn_type(&argument_types, false),
                asm_fn,
                &arguments,
                "exit_group",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    /// Defines a libc-free strlen used by kernel-direct startup.
    pub(super) fn define_kernel_strlen(&mut self) -> Result<FunctionValue<'ctx>, BackendError> {
        if let Some(existing) = self.module.get_function(KERNEL_STRLEN_SYMBOL) {
            return Ok(existing);
        }
        let pointer_ty = self.context.ptr_type(AddressSpace::default());
        let i64_ty = self.context.i64_type();
        let i8_ty = self.context.i8_type();
        let function = self.module.add_function(
            KERNEL_STRLEN_SYMBOL,
            i64_ty.fn_type(&[pointer_ty.into()], false),
            None,
        );
        let entry = self.context.append_basic_block(function, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let params: Vec<_> = function.get_param_iter().collect();
        let base = params[0].into_pointer_value();

        let zero = i64_ty.const_zero();
        let one = i64_ty.const_int(1, false);
        let header = self.context.append_basic_block(function, "strlen_header");
        let body = self.context.append_basic_block(function, "strlen_body");
        let done = self.context.append_basic_block(function, "strlen_done");
        builder
            .build_unconditional_branch(header)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(header);
        let index = builder
            .build_phi(i64_ty, "index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&zero, entry)]);
        builder
            .build_unconditional_branch(body)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(body);
        let current = index.as_basic_value().into_int_value();
        let slot = unsafe {
            builder
                .build_gep(i8_ty, base, &[current], "byte_slot")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let byte = builder
            .build_load(i8_ty, slot, "byte")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let next = builder
            .build_int_add(current, one, "next")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let terminator = builder
            .build_int_compare(IntPredicate::EQ, byte, i8_ty.const_zero(), "is_terminator")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(terminator, done, header)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        index.add_incoming(&[(&next, body)]);

        builder.position_at_end(done);
        builder
            .build_return(Some(&current))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(function)
    }
}

pub(crate) const KERNEL_STRLEN_SYMBOL: &str = "ysa_kernel_strlen";
