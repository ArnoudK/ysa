//! //! GC stack-map trace function generation and edge emission.

use super::{
    AddressSpace, AnyType, AtomicOrdering, BackendError, BasicValue, Builder, FunctionValue,
    IntValue, ModuleLowerer, PointerValue, Type, gc_trace_key, llvm_index, mir_struct_shape,
    type_contains_gc_trace_edges,
};

impl<'ctx> ModuleLowerer<'ctx, '_, '_> {
    pub(super) fn ensure_gc_trace_function(
        &self,
        ty: &Type,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        let key = gc_trace_key(ty);
        if let Some(function) = self.gc_trace_functions.borrow().get(&key).copied() {
            return Ok(function);
        }

        let usize_ty = self.pointer_sized_int_type()?;
        let ptr_ty = self.context.ptr_type(AddressSpace::default());
        let fn_type = self
            .context
            .void_type()
            .fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false);
        let function = self
            .module
            .add_function(&format!("ysa_gc_trace_{key}"), fn_type, None);
        self.set_gc_leaf_attribute(function, true);
        self.gc_trace_functions.borrow_mut().insert(key, function);
        if function.count_basic_blocks() == 0 {
            self.define_gc_trace_function(function, ty)?;
        }
        Ok(function)
    }

    pub(super) fn define_gc_trace_function(
        &self,
        function: FunctionValue<'ctx>,
        element_ty: &Type,
    ) -> Result<(), BackendError> {
        let builder = self.context.create_builder();
        let entry = self.context.append_basic_block(function, "entry");
        let loop_check = self.context.append_basic_block(function, "loop.check");
        let loop_body = self.context.append_basic_block(function, "loop.body");
        let exit = self.context.append_basic_block(function, "exit");
        builder.position_at_end(entry);

        let base = function
            .get_nth_param(0)
            .ok_or_else(|| BackendError::InvalidMir("missing GC trace base param".to_string()))?
            .into_pointer_value();
        let count = function
            .get_nth_param(1)
            .ok_or_else(|| BackendError::InvalidMir("missing GC trace count param".to_string()))?
            .into_int_value();
        let context = function
            .get_nth_param(2)
            .ok_or_else(|| BackendError::InvalidMir("missing GC trace context param".to_string()))?
            .into_pointer_value();
        let index_ptr = builder
            .build_alloca(self.pointer_sized_int_type()?, "trace_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(index_ptr, self.pointer_sized_int_type()?.const_zero())
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_unconditional_branch(loop_check)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_check);
        let index = builder
            .build_load(self.pointer_sized_int_type()?, index_ptr, "trace_index")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let has_more = builder
            .build_int_compare(inkwell::IntPredicate::ULT, index, count, "trace_has_more")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_conditional_branch(has_more, loop_body, exit)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(loop_body);
        let element_ptr =
            self.build_indexed_trace_element_ptr(&builder, base, element_ty, index)?;
        self.emit_gc_trace_edges(&builder, element_ty, element_ptr, context)?;
        let next_index = builder
            .build_int_add(
                index,
                self.pointer_sized_int_type()?.const_int(1, false),
                "trace_next_index",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(index_ptr, next_index)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_unconditional_branch(loop_check)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        builder.position_at_end(exit);
        builder
            .build_return(None)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    pub(super) fn build_indexed_trace_element_ptr(
        &self,
        builder: &Builder<'ctx>,
        base: PointerValue<'ctx>,
        element_ty: &Type,
        index: IntValue<'ctx>,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let i8_ptr = self.context.ptr_type(AddressSpace::default());
        let byte_base = builder
            .build_pointer_cast(base, i8_ptr, "trace_byte_base")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let element_basic_ty = self.lower_basic_type(element_ty)?;
        let element_size = self.pointer_sized_int_type()?.const_int(
            self.target_data
                .get_store_size(&element_basic_ty.as_any_type_enum()),
            false,
        );
        let byte_offset = builder
            .build_int_mul(index, element_size, "trace_byte_offset")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        // SAFETY: the trace function computes element addresses within the allocation range
        // recorded for this block using the target ABI size of the allocated element type.
        unsafe {
            builder
                .build_gep(
                    self.context.i8_type(),
                    byte_base,
                    &[byte_offset],
                    "trace_element_byte_ptr",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))
        }
    }

    pub(super) fn emit_gc_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        match ty {
            Type::Pointer {
                gc_managed: true, ..
            } => self.emit_mark_edge_from_storage(builder, ty, storage_ptr, context_ptr),
            Type::Slice {
                gc_managed: true, ..
            } => self.emit_mark_edge_from_gc_slice(builder, ty, storage_ptr, context_ptr),
            Type::Aggregate(aggregate) => {
                self.emit_aggregate_trace_edges(builder, aggregate, storage_ptr, context_ptr)
            }
            Type::Option(inner) => {
                if !type_contains_gc_trace_edges(inner, self.mir) {
                    return Ok(());
                }
                let option_ty = self.lower_basic_type(ty)?.into_struct_type();
                let typed_ptr = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_option_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let tag_ptr = builder
                    .build_struct_gep(option_ty, typed_ptr, 0, "trace_option_tag_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let tag = builder
                    .build_load(self.context.bool_type(), tag_ptr, "trace_option_tag")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_int_value();
                let current_block = builder.get_insert_block().ok_or_else(|| {
                    BackendError::InvalidMir("missing trace insert block".to_string())
                })?;
                let current_fn = current_block.get_parent().ok_or_else(|| {
                    BackendError::InvalidMir("missing trace parent function".to_string())
                })?;
                let some_block = self
                    .context
                    .append_basic_block(current_fn, "trace.option.some");
                let cont_block = self
                    .context
                    .append_basic_block(current_fn, "trace.option.cont");
                builder
                    .build_conditional_branch(tag, some_block, cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder.position_at_end(some_block);
                let payload_ptr = builder
                    .build_struct_gep(option_ty, typed_ptr, 1, "trace_option_payload_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.emit_gc_trace_edges(builder, inner, payload_ptr, context_ptr)?;
                builder
                    .build_unconditional_branch(cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder.position_at_end(cont_block);
                Ok(())
            }
            Type::ErrorUnion { error, payload } => self.emit_error_union_trace_edges(
                builder,
                ty,
                error,
                payload,
                storage_ptr,
                context_ptr,
            ),
            Type::FixedArray { element, len } => {
                if !type_contains_gc_trace_edges(element, self.mir) {
                    return Ok(());
                }
                let array_ty = self.lower_basic_type(ty)?.into_array_type();
                let typed_ptr = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_array_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                for index in 0..*len {
                    let index = u32::try_from(index).map_err(|_| {
                        BackendError::InvalidMir("fixed array trace index is too large".to_string())
                    })?;
                    let element_ptr = builder
                        .build_struct_gep(array_ty, typed_ptr, index, "trace_array_element_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    self.emit_gc_trace_edges(builder, element, element_ptr, context_ptr)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn emit_aggregate_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        aggregate: &ysa_sema::AggregateType,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let shape = mir_struct_shape(self.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR struct shape for `{}`", aggregate.name))
        })?;
        let key = self
            .mir
            .structs
            .key_for_aggregate(aggregate)
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "aggregate `{}` has unresolved semantic identity",
                    aggregate.name
                ))
            })?;
        let struct_ty = self.struct_types.get(key).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM struct type for `{}`", aggregate.name))
        })?;
        let typed_ptr = builder
            .build_pointer_cast(
                storage_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_struct_ptr",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        for (index, field_ty) in shape.field_types.iter().enumerate() {
            if !type_contains_gc_trace_edges(field_ty, self.mir) {
                continue;
            }
            let field_ptr = builder
                .build_struct_gep(
                    struct_ty,
                    typed_ptr,
                    llvm_index(index, "GC trace field index")?,
                    "trace_field_ptr",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.emit_gc_trace_edges(builder, field_ty, field_ptr, context_ptr)?;
        }
        Ok(())
    }

    pub(super) fn emit_error_union_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        error: &Type,
        payload: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let traces_error = type_contains_gc_trace_edges(error, self.mir);
        let traces_payload = type_contains_gc_trace_edges(payload, self.mir);
        if !traces_error && !traces_payload {
            return Ok(());
        }
        let union_ty = self.lower_basic_type(ty)?.into_struct_type();
        let typed_ptr = builder
            .build_pointer_cast(
                storage_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_error_union_ptr",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let tag_ptr = builder
            .build_struct_gep(union_ty, typed_ptr, 0, "trace_error_union_tag_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let tag = builder
            .build_load(self.context.bool_type(), tag_ptr, "trace_error_union_tag")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let current_fn = builder
            .get_insert_block()
            .and_then(inkwell::basic_block::BasicBlock::get_parent)
            .ok_or_else(|| BackendError::InvalidMir("missing trace parent function".to_string()))?;
        let err_block = self
            .context
            .append_basic_block(current_fn, "trace.error.err");
        let ok_block = self
            .context
            .append_basic_block(current_fn, "trace.error.ok");
        let cont_block = self
            .context
            .append_basic_block(current_fn, "trace.error.cont");
        builder
            .build_conditional_branch(tag, ok_block, err_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(err_block);
        if traces_error {
            let err_ptr = builder
                .build_struct_gep(union_ty, typed_ptr, 1, "trace_error_payload_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.emit_gc_trace_edges(builder, error, err_ptr, context_ptr)?;
        }
        builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(ok_block);
        if traces_payload {
            let ok_ptr = builder
                .build_struct_gep(union_ty, typed_ptr, 2, "trace_ok_payload_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.emit_gc_trace_edges(builder, payload, ok_ptr, context_ptr)?;
        }
        builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(cont_block);
        Ok(())
    }

    pub(super) fn emit_mark_edge_from_storage(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let mark_edge = self
            .symbol_function_values
            .get("ysa_gc_mark_edge")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_mark_edge`".to_string())
            })?;
        let loaded_value = builder
            .build_load(self.lower_basic_type(ty)?, storage_ptr, "trace_edge")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        loaded_value
            .as_instruction_value()
            .ok_or_else(|| BackendError::Llvm("LLVM trace load is not an instruction".into()))?
            .set_atomic_ordering(AtomicOrdering::Acquire)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let loaded = loaded_value.into_pointer_value();
        let raw_ptr = builder
            .build_address_space_cast(
                loaded,
                self.context.ptr_type(AddressSpace::default()),
                "trace_edge_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let _ = builder
            .build_call(
                mark_edge,
                &[context_ptr.into(), raw_ptr.into()],
                "trace_mark_edge",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    pub(super) fn emit_mark_edge_from_gc_slice(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        context_ptr: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let mark_edge = self
            .symbol_function_values
            .get("ysa_gc_mark_edge")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_mark_edge`".to_string())
            })?;
        let slice_ty = self.lower_basic_type(ty)?.into_struct_type();
        let typed_ptr = builder
            .build_pointer_cast(
                storage_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_slice_ptr",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let ptr_field = builder
            .build_struct_gep(slice_ty, typed_ptr, 1, "trace_slice_field_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let gc_ptr_value = builder
            .build_load(
                slice_ty.get_field_type_at_index(1).ok_or_else(|| {
                    BackendError::InvalidMir(
                        "GC slice pointer field is missing from lowered type".to_string(),
                    )
                })?,
                ptr_field,
                "trace_slice_edge",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        gc_ptr_value
            .as_instruction_value()
            .ok_or_else(|| {
                BackendError::Llvm("LLVM slice trace load is not an instruction".into())
            })?
            .set_atomic_ordering(AtomicOrdering::Acquire)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let gc_ptr = gc_ptr_value.into_pointer_value();
        let raw_ptr = builder
            .build_address_space_cast(
                gc_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_slice_edge_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let _ = builder
            .build_call(
                mark_edge,
                &[context_ptr.into(), raw_ptr.into()],
                "trace_mark_slice",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}
