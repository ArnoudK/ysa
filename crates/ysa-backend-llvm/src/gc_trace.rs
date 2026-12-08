//! Typed reference visitors shared by allocation metadata and GC tracing.

use super::gc::reference_pair_pointer_index;
use super::{
    AddressSpace, AnyType, AtomicOrdering, BackendError, BasicValue, Builder, FunctionValue,
    IntValue, ModuleLowerer, PointerValue, Type, gc_trace_key, llvm_index, mir_struct_shape,
    type_contains_gc_trace_edges,
};

#[derive(Clone, Copy)]
pub(super) struct TraceVisitor<'ctx> {
    context: PointerValue<'ctx>,
    visit: PointerValue<'ctx>,
}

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
        let fn_type = self.context.void_type().fn_type(
            &[ptr_ty.into(), usize_ty.into(), ptr_ty.into(), ptr_ty.into()],
            false,
        );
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
        if !type_contains_gc_trace_edges(element_ty, self.mir) {
            builder.position_at_end(entry);
            builder
                .build_return(None)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(());
        }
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
        let visitor = TraceVisitor {
            context,
            visit: function
                .get_nth_param(3)
                .ok_or_else(|| BackendError::InvalidMir("missing trace visitor param".into()))?
                .into_pointer_value(),
        };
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
        self.emit_gc_trace_edges(&builder, element_ty, element_ptr, visitor)?;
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
        visitor: TraceVisitor<'ctx>,
    ) -> Result<(), BackendError> {
        match ty {
            Type::Pointer { .. } | Type::UnknownArray { .. } => {
                self.emit_mark_edge_from_storage(builder, ty, storage_ptr, visitor)
            }
            Type::Slice { .. } | Type::String | Type::Proc { .. } | Type::DynamicProtocol(_) => {
                self.emit_mark_edge_from_gc_slice(builder, ty, storage_ptr, visitor)
            }
            Type::Aggregate(aggregate) => {
                self.emit_aggregate_trace_edges(builder, aggregate, storage_ptr, visitor)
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
                let tag = self.load_trace_tag(builder, tag_ptr, self.context.bool_type())?;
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
                self.emit_gc_trace_edges(builder, inner, payload_ptr, visitor)?;
                builder
                    .build_unconditional_branch(cont_block)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder.position_at_end(cont_block);
                Ok(())
            }
            Type::ErrorUnion { error, payload } => {
                self.emit_error_union_trace_edges(builder, ty, error, payload, storage_ptr, visitor)
            }
            Type::FixedArray { element, len } => {
                if !type_contains_gc_trace_edges(element, self.mir) {
                    return Ok(());
                }
                let trace = self.ensure_gc_trace_function(element)?;
                let base = builder
                    .build_pointer_cast(
                        storage_ptr,
                        self.context.ptr_type(AddressSpace::default()),
                        "trace_array_base",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                builder
                    .build_call(
                        trace,
                        &[
                            base.into(),
                            self.pointer_sized_int_type()?.const_int(*len, false).into(),
                            visitor.context.into(),
                            visitor.visit.into(),
                        ],
                        "",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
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
        visitor: TraceVisitor<'ctx>,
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
        if matches!(shape.kind, ysa_mir::MirAggregateKind::Tag { .. }) {
            return self.emit_tag_trace_edges(builder, shape, struct_ty, typed_ptr, visitor);
        }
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
            self.emit_gc_trace_edges(builder, field_ty, field_ptr, visitor)?;
        }
        Ok(())
    }

    fn emit_tag_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        shape: &ysa_mir::MirStruct,
        struct_ty: inkwell::types::StructType<'ctx>,
        storage: PointerValue<'ctx>,
        visitor: TraceVisitor<'ctx>,
    ) -> Result<(), BackendError> {
        let tag_ty = struct_ty
            .get_field_type_at_index(0)
            .ok_or_else(|| BackendError::InvalidMir("traced tag has no discriminant".into()))?;
        let tag_ptr = builder
            .build_struct_gep(struct_ty, storage, 0, "trace_tag_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let tag = self.load_trace_tag(builder, tag_ptr, tag_ty.into_int_type())?;
        let entry = builder
            .get_insert_block()
            .ok_or_else(|| BackendError::InvalidMir("traced tag has no entry block".into()))?;
        let function = entry
            .get_parent()
            .ok_or_else(|| BackendError::InvalidMir("traced tag has no parent function".into()))?;
        let done = self.context.append_basic_block(function, "trace.tag.done");
        let mut cases = Vec::new();
        for (index, ty) in shape.field_types.iter().enumerate().skip(1) {
            if !type_contains_gc_trace_edges(ty, self.mir) {
                continue;
            }
            let payload = self
                .context
                .append_basic_block(function, "trace.tag.payload");
            let field = llvm_index(index, "tag trace field index")?;
            cases.push((
                tag.get_type().const_int(u64::from(field - 1), false),
                payload,
            ));
            builder.position_at_end(payload);
            let pointer = builder
                .build_struct_gep(struct_ty, storage, field, "trace_tag_payload")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.emit_gc_trace_edges(builder, ty, pointer, visitor)?;
            builder
                .build_unconditional_branch(done)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        builder.position_at_end(entry);
        builder
            .build_switch(tag, done, &cases)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(done);
        Ok(())
    }

    pub(super) fn emit_error_union_trace_edges(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        error: &Type,
        payload: &Type,
        storage_ptr: PointerValue<'ctx>,
        visitor: TraceVisitor<'ctx>,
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
        let tag = self.load_trace_tag(builder, tag_ptr, self.context.bool_type())?;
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
            self.emit_gc_trace_edges(builder, error, err_ptr, visitor)?;
        }
        builder
            .build_unconditional_branch(cont_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder.position_at_end(ok_block);
        if traces_payload {
            let ok_ptr = builder
                .build_struct_gep(union_ty, typed_ptr, 2, "trace_ok_payload_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.emit_gc_trace_edges(builder, payload, ok_ptr, visitor)?;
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
        visitor: TraceVisitor<'ctx>,
    ) -> Result<(), BackendError> {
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
            .build_pointer_cast(
                loaded,
                self.context.ptr_type(AddressSpace::default()),
                "trace_edge_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.emit_trace_visit(builder, visitor, raw_ptr)
    }

    pub(super) fn emit_mark_edge_from_gc_slice(
        &self,
        builder: &Builder<'ctx>,
        ty: &Type,
        storage_ptr: PointerValue<'ctx>,
        visitor: TraceVisitor<'ctx>,
    ) -> Result<(), BackendError> {
        let slice_ty = self.lower_basic_type(ty)?.into_struct_type();
        let typed_ptr = builder
            .build_pointer_cast(
                storage_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_slice_ptr",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let pointer_index = reference_pair_pointer_index(ty).ok_or_else(|| {
            BackendError::InvalidMir("reference pair has no pointer field".into())
        })?;
        let ptr_field = builder
            .build_struct_gep(slice_ty, typed_ptr, pointer_index, "trace_slice_field_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let gc_ptr_value = builder
            .build_load(
                slice_ty
                    .get_field_type_at_index(pointer_index)
                    .ok_or_else(|| {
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
            .build_pointer_cast(
                gc_ptr,
                self.context.ptr_type(AddressSpace::default()),
                "trace_slice_edge_raw",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.emit_trace_visit(builder, visitor, raw_ptr)
    }

    fn emit_trace_visit(
        &self,
        builder: &Builder<'ctx>,
        visitor: TraceVisitor<'ctx>,
        value: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        let ptr = self.context.ptr_type(AddressSpace::default());
        let signature = self
            .context
            .void_type()
            .fn_type(&[ptr.into(), ptr.into()], false);
        builder
            .build_indirect_call(
                signature,
                visitor.visit,
                &[visitor.context.into(), value.into()],
                "trace_visit",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}
