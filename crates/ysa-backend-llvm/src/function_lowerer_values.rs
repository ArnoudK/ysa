use inkwell::{
    AddressSpace, IntPredicate,
    basic_block::BasicBlock,
    context::Context,
    types::BasicTypeEnum,
    values::{BasicValueEnum, IntValue, PointerValue, StructValue},
};
use ysa_mir::{BasicBlockId, Constant, Operand, Place, PlaceIndex, PlaceProjections, Projection};
use ysa_sema::{AllocatorKind, Type};

use super::{
    BackendError, FunctionLowerer, allocator_tag, display_type, place_type_from_locals,
    projected_field_type,
};

fn is_noop_load_coercion(actual: &Type, expected: &Type) -> bool {
    matches!(
        (actual, expected),
        (
            Type::Pointer {
                pointee: actual_pointee,
                mutable: true,
                gc_managed: actual_gc,
                allocator: actual_allocator,
            },
            Type::Pointer {
                pointee: expected_pointee,
                mutable: false,
                gc_managed: expected_gc,
                allocator: expected_allocator,
            },
        ) if actual_pointee == expected_pointee
            && actual_gc == expected_gc
            && actual_allocator == expected_allocator
    ) || matches!(
        (actual, expected),
        (
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: true,
                gc_managed: actual_gc,
                allocator: actual_allocator,
            },
            Type::Slice {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: false,
                gc_managed: expected_gc,
                allocator: expected_allocator,
            },
        ) if actual_element == expected_element
            && actual_zero_terminated == expected_zero_terminated
            && actual_gc == expected_gc
            && actual_allocator == expected_allocator
    ) || matches!(
        (actual, expected),
        (
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: actual_mutable,
                gc_managed: actual_gc,
                ..
            },
            Type::Slice {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: expected_mutable,
                gc_managed: expected_gc,
                allocator: None,
            },
        ) if actual_element == expected_element
            && actual_zero_terminated == expected_zero_terminated
            && actual_mutable == expected_mutable
            && actual_gc == expected_gc
    )
}

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_constant(
        &self,
        constant: &Constant,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => {
                let int_ty = match expected_ty {
                    Some(ty) => self.module.integer_type_for(ty)?,
                    None => self.context().i64_type(),
                };
                Ok(int_ty.const_int(value.cast_unsigned(), true).into())
            }
            Constant::F32(value) => Ok(self
                .context()
                .f32_type()
                .const_float(f64::from(f32::from_bits(*value)))
                .into()),
            Constant::F64(value) => Ok(self
                .context()
                .f64_type()
                .const_float(f64::from_bits(*value))
                .into()),
            Constant::Bool(value) => Ok(self
                .context()
                .bool_type()
                .const_int(u64::from(*value), false)
                .into()),
            Constant::String(value) => self.lower_string_constant(value),
            Constant::Allocator(kind) => {
                let allocator_ty = self.module.allocator_struct_type();
                let mut aggregate = allocator_ty.get_undef();
                aggregate = self
                    .builder
                    .build_insert_value(
                        aggregate,
                        self.context()
                            .i8_type()
                            .const_int(allocator_tag(*kind), false),
                        0,
                        "alloc_kind",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                aggregate = self
                    .builder
                    .build_insert_value(
                        aggregate,
                        self.context()
                            .ptr_type(AddressSpace::default())
                            .const_zero(),
                        1,
                        "alloc_state",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(aggregate.into())
            }
            Constant::Null(ty) => {
                let value_ty = self.module.lower_basic_type(ty)?;
                match value_ty {
                    BasicTypeEnum::PointerType(ptr_ty) => Ok(ptr_ty.const_zero().into()),
                    other => Err(BackendError::InvalidMir(format!(
                        "@null lowered with non-pointer LLVM type `{}`",
                        other.print_to_string()
                    ))),
                }
            }
            Constant::ProcRef { function, .. } => {
                let function = self.module.mir_function_value(*function)?;
                let pointer_type = self.context().ptr_type(AddressSpace::default());
                let callable_type = self
                    .context()
                    .struct_type(&[pointer_type.into(), pointer_type.into()], false);
                let callable = self
                    .builder
                    .build_insert_value(
                        callable_type.get_undef(),
                        function.as_global_value().as_pointer_value(),
                        0,
                        "callable_code",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                let callable = self
                    .builder
                    .build_insert_value(
                        callable,
                        pointer_type.const_null(),
                        1,
                        "callable_environment",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(callable.into())
            }
        }
    }

    fn lower_string_constant(&self, value: &str) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let bytes = value.as_bytes();
        let array = self.context().const_string(bytes, true);
        let global = self
            .module
            .module
            .add_global(array.get_type(), None, "str_literal");
        global.set_initializer(&array);
        global.set_constant(true);
        let len = self.context().i64_type().const_int(
            crate::llvm_len_u64(bytes.len(), "string literal length")?,
            false,
        );
        let ptr = self
            .builder
            .build_pointer_cast(
                global.as_pointer_value(),
                self.context().ptr_type(AddressSpace::default()),
                "str_ptr",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let string_ty = self
            .module
            .lower_basic_type(&Type::String)?
            .into_struct_type();
        let aggregate = self
            .builder
            .build_insert_value(string_ty.get_undef(), len, 0, "str_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        let aggregate = self
            .builder
            .build_insert_value(aggregate, ptr, 1, "str_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(aggregate.into())
    }

    pub(super) fn lower_constant_with_llvm_type(
        &self,
        constant: &Constant,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => match expected_ty {
                BasicTypeEnum::IntType(int_ty) => {
                    Ok(int_ty.const_int(value.cast_unsigned(), true).into())
                }
                other => Err(BackendError::InvalidMir(format!(
                    "integer constant lowered with non-integer LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::F32(value) => match expected_ty {
                BasicTypeEnum::FloatType(float_ty) => Ok(float_ty
                    .const_float(f64::from(f32::from_bits(*value)))
                    .into()),
                other => Err(BackendError::InvalidMir(format!(
                    "f32 constant lowered with non-float LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::F64(value) => match expected_ty {
                BasicTypeEnum::FloatType(float_ty) => {
                    Ok(float_ty.const_float(f64::from_bits(*value)).into())
                }
                other => Err(BackendError::InvalidMir(format!(
                    "f64 constant lowered with non-float LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::Bool(value) => match expected_ty {
                BasicTypeEnum::IntType(int_ty) => {
                    Ok(int_ty.const_int(u64::from(*value), false).into())
                }
                other => Err(BackendError::InvalidMir(format!(
                    "bool constant lowered with non-integer LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::String(_) => self.lower_constant(constant, Some(&Type::String)),
            Constant::Allocator(_) => self.lower_constant(constant, Some(&Type::Allocator)),
            Constant::Null(_) | Constant::ProcRef { .. } => self.lower_constant(constant, None),
        }
    }

    pub(super) fn coerce_loaded_value(
        &self,
        value: BasicValueEnum<'ctx>,
        actual_ty: &Type,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Some(expected_ty) = expected_ty else {
            return Ok(value);
        };
        if actual_ty == expected_ty {
            return Ok(value);
        }
        if is_noop_load_coercion(actual_ty, expected_ty) {
            return Ok(value);
        }
        if matches!(actual_ty, Type::ConstInt)
            && matches!(
                expected_ty,
                Type::I8
                    | Type::I16
                    | Type::I32
                    | Type::I64
                    | Type::U8
                    | Type::U16
                    | Type::U32
                    | Type::U64
                    | Type::USize
                    | Type::ISize
            )
        {
            let target_ty = self.module.integer_type_for(expected_ty)?;
            let value = self
                .builder
                .build_int_cast(value.into_int_value(), target_ty, "constint_cast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(value.into());
        }
        if matches!(
            actual_ty,
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::USize
                | Type::ISize
        ) && matches!(
            expected_ty,
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
                | Type::USize
                | Type::ISize
        ) {
            let target_ty = self.module.integer_type_for(expected_ty)?;
            let value = self
                .builder
                .build_int_cast(value.into_int_value(), target_ty, "int_cast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(value.into());
        }
        Err(BackendError::InvalidMir(format!(
            "LLVM operand coercion from `{}` to `{}` is not implemented",
            display_type(actual_ty),
            display_type(expected_ty)
        )))
    }

    pub(super) fn lower_place_ptr(
        &mut self,
        place: &Place,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let mut ptr = *self.locals.get(place.local.0 as usize).ok_or_else(|| {
            BackendError::InvalidMir(format!("invalid local id `{}`", place.local.0))
        })?;
        let mut current_ty = self
            .function
            .locals
            .get(place.local.0 as usize)
            .map(|local| local.ty.clone())
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
            })?;

        for projection in &place.projections {
            match projection {
                Projection::Deref => {
                    let Type::Pointer { pointee, .. } = &current_ty else {
                        return Err(BackendError::InvalidMir(
                            "deref projection requires a pointer-typed place".to_string(),
                        ));
                    };
                    ptr = self
                        .builder
                        .build_load(
                            self.module
                                .lower_basic_type(&current_ty)?
                                .into_pointer_type(),
                            ptr,
                            "deref_ptr",
                        )
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_pointer_value();
                    current_ty = pointee.as_ref().clone();
                }
                Projection::Index(index) => {
                    (ptr, current_ty) = self.lower_index_projection(ptr, &current_ty, index)?;
                }
                Projection::Field(index) => {
                    let member_ty = projected_field_type(&current_ty, *index, self.module.mir)?;
                    if self.module.aggregate_is_union(&current_ty) {
                        // Union storage is one max-width integer; every member
                        // overlaps at offset zero. With opaque pointers the
                        // subsequent load/store names the member type.
                        let aggregate_ty = self.module.lower_basic_type(&current_ty)?;
                        let struct_ty = aggregate_ty.into_struct_type();
                        // LLVM 15+ opaque pointers: the subsequent
                        // load/store simply names the member type.
                        ptr = self
                            .builder
                            .build_struct_gep(struct_ty, ptr, 0, "union_storage_ptr")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    } else {
                        let aggregate_ty = self.module.lower_basic_type(&current_ty)?;
                        let struct_ty = aggregate_ty.into_struct_type();
                        ptr = self
                            .builder
                            .build_struct_gep(struct_ty, ptr, *index, "field_ptr")
                            .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    }
                    current_ty = member_ty;
                }
            }
        }
        Ok(ptr)
    }

    pub(super) fn place_type(&self, place: &Place) -> Result<Type, BackendError> {
        place_type_from_locals(&self.function.locals, place, self.module.mir)
    }

    fn lower_index_projection(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        index: &PlaceIndex,
    ) -> Result<(PointerValue<'ctx>, Type), BackendError> {
        match ty {
            Type::Slice { element, .. } => self.lower_slice_projection(ptr, ty, element, index),
            Type::UnknownArray { element, .. } => {
                self.lower_unknown_array_projection(ptr, ty, element, index)
            }
            Type::FixedArray { element, len } => {
                self.lower_fixed_array_projection(ptr, ty, element, *len, index)
            }
            _ => Err(BackendError::InvalidMir(
                "index projection requires a slice, fixed array, or unknown-length array place"
                    .to_string(),
            )),
        }
    }

    fn lower_slice_projection(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        element: &Type,
        index: &PlaceIndex,
    ) -> Result<(PointerValue<'ctx>, Type), BackendError> {
        let slice_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let slice = self
            .builder
            .build_load(slice_ty, ptr, "slice_value")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        let len = self
            .builder
            .build_extract_value(slice, 0, "slice_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let index = self.lower_place_index_value(index)?;
        let out_of_bounds = self
            .builder
            .build_int_compare(IntPredicate::UGE, index, len, "slice_oob")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(out_of_bounds, "slice index out of bounds")?;
        let data_ptr = self
            .builder
            .build_extract_value(slice, 1, "slice_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let element_ty = self.module.lower_basic_type(element)?;
        // SAFETY: the emitted trap proves `index < len`; `data_ptr` and `len` came from one slice.
        let element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, data_ptr, &[index], "slice_index_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok((element_ptr, element.clone()))
    }

    fn lower_unknown_array_projection(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        element: &Type,
        index: &PlaceIndex,
    ) -> Result<(PointerValue<'ctx>, Type), BackendError> {
        let array_ptr_ty = self.module.lower_basic_type(ty)?.into_pointer_type();
        let data_ptr = self
            .builder
            .build_load(array_ptr_ty, ptr, "unknown_array_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let index = self.lower_place_index_value(index)?;
        let element_ty = self.module.lower_basic_type(element)?;
        // SAFETY: semantic analysis establishes the unknown-array element type used by this GEP.
        let element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, data_ptr, &[index], "unknown_array_index_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok((element_ptr, element.clone()))
    }

    fn lower_fixed_array_projection(
        &mut self,
        ptr: PointerValue<'ctx>,
        ty: &Type,
        element: &Type,
        len: u64,
        index: &PlaceIndex,
    ) -> Result<(PointerValue<'ctx>, Type), BackendError> {
        let index = self.lower_place_index_value(index)?;
        let len_value = self.module.context.i64_type().const_int(len, false);
        let out_of_bounds = self
            .builder
            .build_int_compare(IntPredicate::UGE, index, len_value, "array_oob")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(out_of_bounds, "fixed array index out of bounds")?;
        let array_ty = self.module.lower_basic_type(ty)?;
        // SAFETY: the emitted trap proves `index < len`; `ptr` addresses this fixed-array type.
        let element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(
                    array_ty,
                    ptr,
                    &[self.context().i64_type().const_zero(), index],
                    "array_index_ptr",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok((element_ptr, element.clone()))
    }

    pub(super) fn block(&self, id: BasicBlockId) -> Result<BasicBlock<'ctx>, BackendError> {
        self.blocks.get(id.0 as usize).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM basic block for MIR block `{}`", id.0))
        })
    }

    pub(super) fn context(&self) -> &'ctx Context {
        self.module.context
    }

    fn lower_place_index_value(
        &mut self,
        index: &PlaceIndex,
    ) -> Result<IntValue<'ctx>, BackendError> {
        match index {
            PlaceIndex::Const(value) => Ok(self
                .lower_operand_with_type(&Operand::Const(Constant::Int(*value)), Some(&Type::U64))?
                .into_int_value()),
            PlaceIndex::Local(local) => Ok(self
                .lower_operand_with_type(
                    &Operand::Copy(Place {
                        local: *local,
                        projections: PlaceProjections::new(),
                    }),
                    Some(&Type::U64),
                )?
                .into_int_value()),
        }
    }

    pub(super) fn assert_allocator_matches(
        &mut self,
        allocator_value: &Operand,
        expected: AllocatorKind,
    ) -> Result<StructValue<'ctx>, BackendError> {
        let allocator = self
            .lower_operand_with_type(allocator_value, Some(&Type::Allocator))?
            .into_struct_value();
        let kind = self
            .builder
            .build_extract_value(allocator, 0, "allocator_kind")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let expected = self
            .context()
            .i8_type()
            .const_int(allocator_tag(expected), false);
        let mismatch = self
            .builder
            .build_int_compare(IntPredicate::NE, kind, expected, "allocator_kind_mismatch")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(mismatch, "allocator kind mismatch")?;
        Ok(allocator)
    }

    pub(super) fn lower_gc_allocator_state(
        &mut self,
        allocator_value: &Operand,
        expected: AllocatorKind,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let allocator = self.assert_allocator_matches(allocator_value, expected)?;
        let state = self
            .builder
            .build_extract_value(allocator, 1, "allocator_state")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        Ok(state)
    }
}
