use super::gc::reference_pair_pointer_index;
use inkwell::{
    AtomicOrdering,
    values::{BasicValue, BasicValueEnum, PointerValue},
};
use ysa_sema::Type;

use super::{BackendError, FunctionLowerer, mir_struct_shape, type_contains_gc_trace_edges};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn store_value(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), BackendError> {
        if !self.module.module_uses_gc() || !type_contains_gc_trace_edges(ty, self.module.mir) {
            self.builder
                .build_store(ptr, value)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(());
        }
        self.store_traced_value(ptr, ty, value)
    }

    pub(super) fn load_value(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        name: &str,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if !self.module.module_uses_gc() || !type_contains_gc_trace_edges(ty, self.module.mir) {
            return self
                .builder
                .build_load(self.module.lower_basic_type(ty)?, ptr, name)
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        self.load_traced_value(ptr, ty)
    }

    fn load_traced_value(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match ty {
            Type::Pointer { .. } | Type::UnknownArray { .. } => {
                let value = self
                    .builder
                    .build_load(self.module.lower_basic_type(ty)?, ptr, "gc_pointer_load")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                value
                    .as_instruction_value()
                    .ok_or_else(|| {
                        BackendError::Llvm("LLVM GC pointer load is not an instruction".into())
                    })?
                    .set_atomic_ordering(AtomicOrdering::Acquire)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(value)
            }
            Type::Slice { .. } | Type::String | Type::Proc { .. } | Type::DynamicProtocol(_) => {
                self.load_traced_slice(ptr, ty)
            }
            Type::Aggregate(aggregate) => self.load_traced_aggregate(ptr, ty, aggregate),
            Type::Option(inner) => {
                self.load_tagged_value(ptr, ty, &[Type::Bool, inner.as_ref().clone()])
            }
            Type::ErrorUnion { error, payload } => self.load_tagged_value(
                ptr,
                ty,
                &[Type::Bool, error.as_ref().clone(), payload.as_ref().clone()],
            ),
            Type::FixedArray { element, len } => self.load_traced_array(ptr, ty, element, *len),
            _ => self
                .builder
                .build_load(self.module.lower_basic_type(ty)?, ptr, "gc_plain_load")
                .map_err(|error| BackendError::Llvm(error.to_string())),
        }
    }

    fn load_traced_slice(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let llvm_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let pointer_index = reference_pair_pointer_index(ty).ok_or_else(|| {
            BackendError::InvalidMir("reference pair has no pointer field".into())
        })?;
        let mut result = llvm_ty.get_undef();
        for index in 0..2 {
            let field_ptr = self
                .builder
                .build_struct_gep(llvm_ty, ptr, index, "gc_slice_load_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let field_ty = llvm_ty.get_field_type_at_index(index).ok_or_else(|| {
                BackendError::InvalidMir(format!("GC slice field {index} is missing"))
            })?;
            let field = self
                .builder
                .build_load(field_ty, field_ptr, "gc_slice_field_load")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            if index == pointer_index {
                field
                    .as_instruction_value()
                    .ok_or_else(|| {
                        BackendError::Llvm(
                            "LLVM GC slice pointer load is not an instruction".into(),
                        )
                    })?
                    .set_atomic_ordering(AtomicOrdering::Acquire)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
            result = self
                .builder
                .build_insert_value(result, field, index, "gc_slice_load_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
        }
        Ok(result.into())
    }

    fn load_traced_aggregate(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        aggregate: &ysa_sema::AggregateType,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "missing traced aggregate layout for `{}`",
                aggregate.name
            ))
        })?;
        if matches!(shape.kind, ysa_mir::MirAggregateKind::Tag { .. }) {
            return self.load_tagged_value(ptr, ty, &shape.field_types);
        }
        let llvm_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let mut result = llvm_ty.get_undef();
        for (index, field_ty) in shape.field_types.iter().enumerate() {
            let llvm_index = crate::llvm_index(index, "traced load field index")?;
            let field_ptr = self
                .builder
                .build_struct_gep(llvm_ty, ptr, llvm_index, "gc_field_load_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let field = self.load_value(field_ptr, field_ty, "gc_field_load")?;
            result = self
                .builder
                .build_insert_value(result, field, llvm_index, "gc_field_load_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
        }
        Ok(result.into())
    }

    fn load_traced_array(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        element: &Type,
        len: u64,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let llvm_ty = self.module.lower_basic_type(ty)?.into_array_type();
        let mut result = llvm_ty.get_undef();
        for index in 0..len {
            let llvm_index = u32::try_from(index).map_err(|_| {
                BackendError::InvalidMir(
                    "traced array load index exceeds LLVM's u32 index space".into(),
                )
            })?;
            // SAFETY: `index` is bounded by the fixed-array length carried by `ty`.
            let field_ptr = unsafe {
                self.builder
                    .build_in_bounds_gep(
                        llvm_ty,
                        ptr,
                        &[
                            self.module.context.i64_type().const_zero(),
                            self.module.context.i64_type().const_int(index, false),
                        ],
                        "gc_array_load_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };
            let field = self.load_value(field_ptr, element, "gc_array_load")?;
            result = self
                .builder
                .build_insert_value(result, field, llvm_index, "gc_array_load_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_array_value();
        }
        Ok(result.into())
    }

    fn load_tagged_value(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        fields: &[Type],
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let llvm_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let mut result = llvm_ty.get_undef();
        for (index, field_ty) in fields.iter().enumerate() {
            let llvm_index = crate::llvm_index(index, "tagged traced load field index")?;
            let field_ptr = self
                .builder
                .build_struct_gep(llvm_ty, ptr, llvm_index, "gc_tagged_load_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let field = if index == 0 {
                self.module
                    .load_trace_tag(
                        self.builder,
                        field_ptr,
                        self.module.lower_basic_type(field_ty)?.into_int_type(),
                    )?
                    .into()
            } else {
                self.load_value(field_ptr, field_ty, "gc_tagged_load")?
            };
            result = self
                .builder
                .build_insert_value(result, field, llvm_index, "gc_tagged_load_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
        }
        Ok(result.into())
    }

    fn store_traced_value(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), BackendError> {
        match ty {
            Type::Pointer { .. } | Type::UnknownArray { .. } => {
                self.store_gc_pointer(ptr, value.into_pointer_value())
            }
            Type::Slice { .. } | Type::String | Type::Proc { .. } | Type::DynamicProtocol(_) => {
                let llvm_ty = self.module.lower_basic_type(ty)?.into_struct_type();
                let pointer_index = reference_pair_pointer_index(ty).ok_or_else(|| {
                    BackendError::InvalidMir("reference pair has no pointer field".into())
                })?;
                let value = value.into_struct_value();
                for index in 0..2 {
                    let field_ptr = self
                        .builder
                        .build_struct_gep(llvm_ty, ptr, index, "gc_slice_store_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    let field = self
                        .builder
                        .build_extract_value(value, index, "gc_slice_store_value")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    if index == pointer_index {
                        self.store_gc_pointer(field_ptr, field.into_pointer_value())?;
                    } else {
                        self.builder
                            .build_store(field_ptr, field)
                            .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    }
                }
                Ok(())
            }
            Type::Aggregate(aggregate) => self.store_traced_aggregate(ptr, ty, aggregate, value),
            Type::Option(inner) => {
                self.store_tagged_value(ptr, ty, &[Type::Bool, inner.as_ref().clone()], value)
            }
            Type::ErrorUnion { error, payload } => self.store_tagged_value(
                ptr,
                ty,
                &[Type::Bool, error.as_ref().clone(), payload.as_ref().clone()],
                value,
            ),
            Type::FixedArray { element, len } => {
                let llvm_ty = self.module.lower_basic_type(ty)?.into_array_type();
                let value = value.into_array_value();
                for index in 0..*len {
                    let llvm_index = u32::try_from(index).map_err(|_| {
                        BackendError::InvalidMir(
                            "traced array store index exceeds LLVM's u32 index space".into(),
                        )
                    })?;
                    let field_ptr = unsafe {
                        self.builder
                            .build_in_bounds_gep(
                                llvm_ty,
                                ptr,
                                &[
                                    self.module.context.i64_type().const_zero(),
                                    self.module.context.i64_type().const_int(index, false),
                                ],
                                "gc_array_store_ptr",
                            )
                            .map_err(|error| BackendError::Llvm(error.to_string()))?
                    };
                    let field = self
                        .builder
                        .build_extract_value(value, llvm_index, "gc_array_store_value")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    self.store_value(field_ptr, element, field)?;
                }
                Ok(())
            }
            _ => {
                self.builder
                    .build_store(ptr, value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
        }
    }

    fn store_traced_aggregate(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        aggregate: &ysa_sema::AggregateType,
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), BackendError> {
        let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "missing traced aggregate layout for `{}`",
                aggregate.name
            ))
        })?;
        if matches!(shape.kind, ysa_mir::MirAggregateKind::Tag { .. }) {
            return self.store_tagged_value(ptr, ty, &shape.field_types, value);
        }
        let llvm_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let value = value.into_struct_value();
        for (index, field_ty) in shape.field_types.iter().enumerate() {
            let llvm_index = crate::llvm_index(index, "traced store field index")?;
            let field_ptr = self
                .builder
                .build_struct_gep(llvm_ty, ptr, llvm_index, "gc_field_store_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let field = self
                .builder
                .build_extract_value(value, llvm_index, "gc_field_store_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.store_value(field_ptr, field_ty, field)?;
        }
        Ok(())
    }

    fn store_tagged_value(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        fields: &[Type],
        value: BasicValueEnum<'ctx>,
    ) -> Result<(), BackendError> {
        let llvm_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let value = value.into_struct_value();
        // Publish the active discriminant only after storing its payload.
        for (index, field_ty) in fields.iter().enumerate().skip(1) {
            let llvm_index = crate::llvm_index(index, "tagged traced store field index")?;
            let field_ptr = self
                .builder
                .build_struct_gep(llvm_ty, ptr, llvm_index, "gc_tagged_store_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let field = self
                .builder
                .build_extract_value(value, llvm_index, "gc_tagged_store_value")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.store_value(field_ptr, field_ty, field)?;
        }
        let tag_ptr = self
            .builder
            .build_struct_gep(llvm_ty, ptr, 0, "gc_tag_store_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let tag = self
            .builder
            .build_extract_value(value, 0, "gc_tag_store_value")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        self.module.store_trace_tag(self.builder, tag_ptr, tag)?;
        Ok(())
    }

    fn store_gc_pointer(
        &mut self,
        ptr: PointerValue<'ctx>,
        value: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        self.publish_gc_edge(ptr, value)?;
        let store = self
            .builder
            .build_store(ptr, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        store
            .set_atomic_ordering(inkwell::AtomicOrdering::Release)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    pub(super) fn publish_gc_edge(
        &mut self,
        ptr: PointerValue<'ctx>,
        value: PointerValue<'ctx>,
    ) -> Result<(), BackendError> {
        if !self.module.module_uses_gc() {
            return Ok(());
        }
        let write_barrier = self
            .module
            .symbol_function_values
            .get("ysa_gc_write_barrier")
            .ok_or_else(|| BackendError::InvalidMir("collector write barrier is missing".into()))?;
        let raw_pointer = self.context().ptr_type(inkwell::AddressSpace::default());
        let slot = self
            .builder
            .build_pointer_cast(ptr, raw_pointer, "barrier_slot")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let edge = self
            .builder
            .build_pointer_cast(value, raw_pointer, "barrier_edge")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_call(*write_barrier, &[slot.into(), edge.into()], "")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}
