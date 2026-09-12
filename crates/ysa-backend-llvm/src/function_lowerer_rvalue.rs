//! Exhaustive MIR rvalue dispatch for LLVM function lowering.
use std::sync::Arc;

use inkwell::{
    IntPredicate,
    basic_block::BasicBlock,
    types::{BasicMetadataTypeEnum, BasicType},
    values::{BasicMetadataValueEnum, BasicValueEnum, CallSiteValue, FunctionValue},
};
use ysa_mir::{CallAbi, CallOperands, CallTarget, Operand, Rvalue, SourceInfo};
use ysa_sema::{AllocatorKind, Type};

use super::{
    BackendError, ExternAbiKind, ExternParamAbi, ExternReturnAbi, FunctionLowerer, allocator_tag,
    lower_variant_value, mir_struct_shape,
};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    fn lower_indirect_call_rvalue(
        &mut self,
        rvalue: &Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Rvalue::CallPtr {
            ty,
            callee,
            params,
            return_type,
            args,
            ..
        } = rvalue
        else {
            return Err(BackendError::InvalidMir(
                "memory evaluator received an incompatible rvalue".into(),
            ));
        };
        self.lower_indirect_call(ty, callee, params, return_type, args)
    }

    fn lower_memory_rvalue(
        &mut self,
        rvalue: &Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            Rvalue::MemCopy {
                dst, src, count, ..
            } => self.lower_mem_copy(dst, src, count.as_ref()),
            Rvalue::MemSet { dst, value, .. } => self.lower_mem_set(dst, value),
            _ => Err(BackendError::InvalidMir(
                "memory evaluator received an incompatible rvalue".into(),
            )),
        }
    }

    pub(super) fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            Rvalue::Assert {
                condition, info, ..
            } => self.lower_assertion(condition, info),
            Rvalue::Use { operand, ty, .. } => self.lower_use(operand, ty, expected_ty),
            Rvalue::AtomicInit { .. }
            | Rvalue::AtomicLoad { .. }
            | Rvalue::AtomicStore { .. }
            | Rvalue::AtomicRmw { .. }
            | Rvalue::AtomicCompareExchange { .. } => self.lower_atomic_rvalue(rvalue),
            Rvalue::VolatileLoad { .. } | Rvalue::VolatileStore { .. } => {
                self.lower_volatile_rvalue(rvalue)
            }
            Rvalue::Binary {
                ty, lhs, op, rhs, ..
            } => self.lower_binary(ty, *op, lhs, rhs),
            Rvalue::Compare {
                ty, lhs, op, rhs, ..
            } => self.lower_compare(ty, *op, lhs, rhs),
            Rvalue::AggregateStruct { ty, fields, .. } => self.lower_aggregate(ty, fields),
            Rvalue::Variant {
                ty,
                variant_index,
                payload,
                ..
            } => self.lower_variant(ty, expected_ty, *variant_index, payload.as_ref()),
            Rvalue::AddressOf { place, .. } => Ok(self.lower_place_ptr(place)?.into()),
            Rvalue::Cast {
                ty,
                source_ty,
                value,
                kind,
                ..
            } => self.lower_cast(*kind, ty, source_ty, value),
            Rvalue::GcEnable { .. } => Err(BackendError::InvalidMir(
                "GC enable cannot appear in a value position".to_string(),
            )),
            Rvalue::InitGc { .. } => self.lower_gc_allocator_value(),
            Rvalue::GcAllocator { gc, .. } => self.lower_operand_with_type(gc, Some(&Type::Gc)),
            Rvalue::GcSpawn { .. } | Rvalue::GcJoin { .. } => self.lower_gc_thread_rvalue(rvalue),
            Rvalue::Collect { source, gc } => self.lower_collect(gc, source),
            Rvalue::Realloc {
                allocator_value,
                ty,
                value,
                count,
                ..
            } => self.lower_realloc(allocator_value, ty, value, count),
            Rvalue::Free {
                allocator_value,
                value,
                ..
            } => self.lower_free(allocator_value, value),
            Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => self.lower_memory_rvalue(rvalue),
            Rvalue::Alloc {
                allocator_value,
                ty,
                element_ty,
                count,
                ..
            } => self.lower_alloc(allocator_value, ty, element_ty, count),
            Rvalue::Call {
                source,
                ty,
                callee,
                abi,
                safepoint,
                args,
                params,
            } => {
                self.lower_direct_call_rvalue(source, ty, callee, *abi, *safepoint, (args, params))
            }
            Rvalue::CallPtr { .. } => self.lower_indirect_call_rvalue(rvalue),
            Rvalue::Closure {
                function,
                environment,
                ..
            } => self.lower_closure(*function, environment),
            Rvalue::ProtocolObject { .. } | Rvalue::ProtocolCall { .. } => {
                self.lower_protocol_rvalue(rvalue)
            }
            Rvalue::SliceIndex {
                element_ty,
                slice,
                index,
                ..
            } => self.lower_slice_index(element_ty, slice, index),
            Rvalue::SliceRange {
                ty,
                slice,
                start,
                end,
                ..
            } => self.lower_slice_range(ty, slice, start, end.as_ref()),
            Rvalue::Not { operand, .. } => self.lower_not(operand),
        }
    }

    fn lower_use(
        &mut self,
        operand: &Operand,
        ty: &Type,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let effective_ty = match (ty, expected_ty) {
            (Type::ConstInt, Some(expected_ty)) => expected_ty,
            _ => ty,
        };
        self.lower_operand_with_type(operand, Some(effective_ty))
    }

    fn lower_variant(
        &mut self,
        ty: &Type,
        expected_ty: Option<&Type>,
        variant_index: u32,
        payload: Option<&Operand>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let variant_ty = match expected_ty {
            Some(Type::Option(inner)) if matches!(ty, Type::Option(_)) => {
                Type::Option(Arc::clone(inner))
            }
            _ => ty.clone(),
        };
        lower_variant_value(self, &variant_ty, variant_index, payload)
    }

    /// Lowers a union value literal: the single member value widens into the
    /// union's max-width integer storage slot.
    fn lower_union_aggregate(
        &mut self,
        aggregate: &ysa_sema::AggregateType,
        fields: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if fields.len() != 1 {
            return Err(BackendError::InvalidMir(format!(
                "union `{}` literal must carry exactly one member operand",
                aggregate.name
            )));
        }
        let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR struct shape for `{}`", aggregate.name))
        })?;
        let mut width = 8u32;
        for member_ty in &shape.field_types {
            width = width.max(self.module.member_storage_width(member_ty)?);
        }
        let storage_ty =
            self.module
                .context
                .custom_width_int_type(std::num::NonZeroU32::new(width).ok_or_else(|| {
                    BackendError::InvalidMir("union storage width is zero".into())
                })?)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        // The rvalue records one operand without naming its member. Lower it
        // untyped (integer constants arrive as i64) and normalize into the
        // storage slot: writes replace the whole storage, zero-padding beyond
        // the member width.
        let member_value = self.lower_operand(&fields[0])?;
        let widened = self.widen_to_storage(member_value, storage_ty)?;
        let union_ty = self
            .module
            .struct_types
            .get(
                &self
                    .module
                    .mir
                    .structs
                    .key_for_aggregate(aggregate)
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "aggregate `{}` has unresolved semantic identity",
                            aggregate.name
                        ))
                    })?
                    .clone(),
            )
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing LLVM struct type for `{}`",
                    aggregate.name
                ))
            })?;
        let union_value = union_ty.get_undef();
        let inserted = self
            .builder
            .build_insert_value(union_value, widened, 0, "union_storage_init")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(BasicValueEnum::StructValue(inserted.into_struct_value()))
    }

    /// Widens a scalar member value into the union's integer storage.
    ///
    /// Integers sign- or zero-extend, booleans and flags zero-extend, and
    /// floats are bit-cast before widening. The stored bits are exactly the
    /// little-endian bytes of the written member.
    fn widen_to_storage(
        &self,
        value: BasicValueEnum<'ctx>,
        storage_ty: inkwell::types::IntType<'ctx>,
    ) -> Result<inkwell::values::IntValue<'ctx>, BackendError> {
        let int_value = match value {
            BasicValueEnum::IntValue(int) => int,
            BasicValueEnum::FloatValue(float) => {
                let bits_ty = self
                    .module
                    .context
                    .custom_width_int_type(
                        std::num::NonZeroU32::new(float.get_type().get_bit_width()).ok_or_else(
                            || BackendError::InvalidMir("float bit-cast width is zero".into()),
                        )?,
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.builder
                    .build_bit_cast(float, bits_ty, "union_float_bits")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_int_value()
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "union member must be scalar plain data; found `{}`",
                    other.get_type()
                )));
            }
        };
        if int_value.get_type().get_bit_width() >= storage_ty.get_bit_width() {
            return self
                .builder
                .build_int_truncate(int_value, storage_ty, "union_store_trunc")
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        self.builder
            .build_int_z_extend(int_value, storage_ty, "union_store_zext")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn lower_aggregate(
        &mut self,
        ty: &Type,
        fields: &[Operand],
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if let Type::FixedArray { element, len } = ty {
            if u64::try_from(fields.len()).ok() != Some(*len) {
                return Err(BackendError::InvalidMir(format!(
                    "fixed array element count mismatch: expected {}, got {}",
                    len,
                    fields.len()
                )));
            }
            let array_ty = self.module.lower_basic_type(ty)?.into_array_type();
            let mut array_value = array_ty.get_undef();
            for (index, operand) in fields.iter().enumerate() {
                let value = self.lower_operand_with_type(operand, Some(element))?;
                array_value = self
                    .builder
                    .build_insert_value(
                        array_value,
                        value,
                        crate::llvm_index(index, "array element index")?,
                        "insert_element",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_array_value();
            }
            return Ok(array_value.into());
        }
        let Type::Aggregate(aggregate) = ty else {
            return Err(BackendError::InvalidMir(
                "aggregate struct rvalue must carry a struct type".to_string(),
            ));
        };
        if self.module.aggregate_is_union(ty) {
            return self.lower_union_aggregate(aggregate, fields);
        }
        let key = self
            .module
            .mir
            .structs
            .key_for_aggregate(aggregate)
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "aggregate `{}` has unresolved semantic identity",
                    aggregate.name
                ))
            })?;
        let struct_ty = self.module.struct_types.get(key).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM struct type for `{}`", aggregate.name))
        })?;
        let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR struct shape for `{}`", aggregate.name))
        })?;
        let mut aggregate_value = struct_ty.get_undef();
        for (index, operand) in fields.iter().enumerate() {
            let field_ty = shape.field_types.get(index).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "field index {} out of bounds for `{}`",
                    index, aggregate.name
                ))
            })?;
            let field = self.lower_operand_with_type(operand, Some(field_ty))?;
            aggregate_value = self
                .builder
                .build_insert_value(
                    aggregate_value,
                    field,
                    crate::llvm_index(index, "aggregate field index")?,
                    "insert_field",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
        }
        Ok(aggregate_value.into())
    }

    fn lower_indirect_call(
        &mut self,
        ty: &Type,
        callee: &Operand,
        params: &ysa_sema::ProcTypeParams,
        return_type: &Type,
        args: &CallOperands,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let param_types = params
            .iter()
            .map(|param| self.module.lower_basic_type(&param.ty))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(BasicMetadataTypeEnum::from)
            .collect::<Vec<_>>();
        let fn_type = match self.module.lower_return_type(return_type)? {
            Some(return_ty) => return_ty.fn_type(&param_types, false),
            None => self.context().void_type().fn_type(&param_types, false),
        };
        let callable = self.lower_operand(callee)?.into_struct_value();
        let callee_value = self
            .builder
            .build_extract_value(callable, 0, "callable_code")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let environment = self
            .builder
            .build_extract_value(callable, 1, "callable_environment")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let llvm_args = args
            .iter()
            .zip(params.iter())
            .map(|(arg, param)| {
                let param_ty = self.module.lower_basic_type(&param.ty)?;
                self.lower_operand_with_llvm_type(arg, param_ty)
                    .map(Into::into)
            })
            .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
        let environment_address = self
            .builder
            .build_ptr_to_int(
                environment,
                self.context().i64_type(),
                "callable_environment_address",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let has_environment = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                environment_address,
                self.context().i64_type().const_zero(),
                "callable_has_environment",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let plain_block = self
            .context()
            .append_basic_block(self.llvm_function, "callable_plain");
        let closure_block = self
            .context()
            .append_basic_block(self.llvm_function, "callable_closure");
        let continue_block = self
            .context()
            .append_basic_block(self.llvm_function, "callable_continue");
        self.builder
            .build_conditional_branch(has_environment, closure_block, plain_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(plain_block);
        let plain_call = self
            .builder
            .build_indirect_call(fn_type, callee_value, &llvm_args, "callable_plain_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unconditional_branch(continue_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(closure_block);
        let environment_type = self.context().ptr_type(inkwell::AddressSpace::default());
        let mut closure_param_types = Vec::with_capacity(param_types.len() + 1);
        closure_param_types.push(environment_type.into());
        closure_param_types.extend(param_types.iter().copied());
        let closure_fn_type = match self.module.lower_return_type(return_type)? {
            Some(return_ty) => return_ty.fn_type(&closure_param_types, false),
            None => self
                .context()
                .void_type()
                .fn_type(&closure_param_types, false),
        };
        let mut closure_args = Vec::with_capacity(llvm_args.len() + 1);
        closure_args.push(environment.into());
        closure_args.extend(llvm_args.iter().copied());
        let closure_call = self
            .builder
            .build_indirect_call(
                closure_fn_type,
                callee_value,
                &closure_args,
                "callable_closure_call",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unconditional_branch(continue_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;

        self.builder.position_at_end(continue_block);
        self.merge_callable_results(ty, plain_call, closure_call, plain_block, closure_block)
    }

    fn merge_callable_results(
        &mut self,
        ty: &Type,
        plain_call: CallSiteValue<'ctx>,
        closure_call: CallSiteValue<'ctx>,
        plain_block: BasicBlock<'ctx>,
        closure_block: BasicBlock<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if ty == &Type::Unit {
            return Ok(self.context().struct_type(&[], false).get_undef().into());
        }
        let plain_value = plain_call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir("non-unit plain callable did not produce a value".to_string())
        })?;
        let closure_value = closure_call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir(
                "non-unit environment callable did not produce a value".to_string(),
            )
        })?;
        let expected_ty = self.module.lower_basic_type(ty)?;
        let plain_value = self.coerce_value_to_llvm_type(plain_value, expected_ty)?;
        let closure_value = self.coerce_value_to_llvm_type(closure_value, expected_ty)?;
        let phi = self
            .builder
            .build_phi(expected_ty, "callable_result")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        phi.add_incoming(&[(&plain_value, plain_block), (&closure_value, closure_block)]);
        Ok(phi.as_basic_value())
    }

    fn lower_protocol_rvalue(
        &mut self,
        value: &Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match value {
            Rvalue::ProtocolObject {
                object, methods, ..
            } => self.lower_protocol_object(object, methods),
            Rvalue::ProtocolCall {
                ty,
                object,
                method_index,
                params,
                args,
                ..
            } => self.lower_protocol_call(ty, object, *method_index, params, args),
            _ => Err(BackendError::InvalidMir(
                "non-protocol rvalue reached protocol lowering".to_string(),
            )),
        }
    }

    fn lower_closure(
        &mut self,
        function: ysa_mir::FunctionId,
        environment: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let code = self
            .module
            .mir_function_value(function)?
            .as_global_value()
            .as_pointer_value();
        let environment = self.lower_operand(environment)?.into_pointer_value();
        let pointer_type = self.context().ptr_type(inkwell::AddressSpace::default());
        let callable_type = self
            .context()
            .struct_type(&[pointer_type.into(), pointer_type.into()], false);
        let callable = self
            .builder
            .build_insert_value(callable_type.get_undef(), code, 0, "closure_code")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        self.builder
            .build_insert_value(callable, environment, 1, "closure_environment")
            .map_err(|error| BackendError::Llvm(error.to_string()))
            .map(|value| value.into_struct_value().into())
    }

    fn lower_protocol_object(
        &mut self,
        object: &Operand,
        methods: &[ysa_mir::FunctionId],
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let object = self.lower_operand(object)?.into_pointer_value();
        let pointer_type = self.context().ptr_type(inkwell::AddressSpace::default());
        let method_pointers = methods
            .iter()
            .map(|method| {
                self.module
                    .mir_function_value(*method)
                    .map(|function| function.as_global_value().as_pointer_value())
            })
            .collect::<Result<Vec<_>, BackendError>>()?;
        let method_array = pointer_type.const_array(&method_pointers);
        let table_name = format!(
            "ysa.protocol.table.{}",
            methods
                .iter()
                .map(|method| method.0.to_string())
                .collect::<Vec<_>>()
                .join(".")
        );
        let table = if let Some(table) = self.module.module.get_global(&table_name) {
            table
        } else {
            let table = self
                .module
                .module
                .add_global(method_array.get_type(), None, &table_name);
            table.set_constant(true);
            table.set_initializer(&method_array);
            table
        };
        let protocol_type = self
            .context()
            .struct_type(&[pointer_type.into(), pointer_type.into()], false);
        let value = self
            .builder
            .build_insert_value(protocol_type.get_undef(), object, 0, "protocol_object")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        self.builder
            .build_insert_value(value, table.as_pointer_value(), 1, "protocol_method_table")
            .map_err(|error| BackendError::Llvm(error.to_string()))
            .map(|value| value.into_struct_value().into())
    }

    fn lower_protocol_call(
        &mut self,
        ty: &Type,
        object: &Operand,
        method_index: u32,
        params: &[ysa_sema::ProcTypeParam],
        args: &CallOperands,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let protocol = self.lower_operand(object)?.into_struct_value();
        let object_pointer = self
            .builder
            .build_extract_value(protocol, 0, "protocol_object_pointer")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let table_pointer = self
            .builder
            .build_extract_value(protocol, 1, "protocol_method_table_pointer")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let pointer_type = self.context().ptr_type(inkwell::AddressSpace::default());
        // SAFETY: MIR validation guarantees a protocol-table receiver. Semantic lowering supplies
        // the declaration-order slot into the immutable table emitted with this protocol object.
        let method_pointer_address = unsafe {
            self.builder
                .build_gep(
                    pointer_type,
                    table_pointer,
                    &[self
                        .context()
                        .i64_type()
                        .const_int(u64::from(method_index), false)],
                    "protocol_method_pointer_address",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let method_pointer = self
            .builder
            .build_load(
                pointer_type,
                method_pointer_address,
                "protocol_method_pointer",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let mut param_types = Vec::with_capacity(params.len() + 1);
        param_types.push(pointer_type.into());
        param_types.extend(
            params
                .iter()
                .map(|param| self.module.lower_basic_type(&param.ty).map(Into::into))
                .collect::<Result<Vec<BasicMetadataTypeEnum<'ctx>>, BackendError>>()?,
        );
        let fn_type = match self.module.lower_return_type(ty)? {
            Some(return_ty) => return_ty.fn_type(&param_types, false),
            None => self.context().void_type().fn_type(&param_types, false),
        };
        let mut llvm_args = Vec::with_capacity(args.len() + 1);
        llvm_args.push(object_pointer.into());
        llvm_args.extend(
            args.iter()
                .zip(params)
                .map(|(arg, param)| {
                    let param_ty = self.module.lower_basic_type(&param.ty)?;
                    self.lower_operand_with_llvm_type(arg, param_ty)
                        .map(Into::into)
                })
                .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, BackendError>>()?,
        );
        let call = self
            .builder
            .build_indirect_call(fn_type, method_pointer, &llvm_args, "protocol_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if ty == &Type::Unit {
            return Ok(self.context().struct_type(&[], false).get_undef().into());
        }
        call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir(
                "non-unit dynamic protocol call did not produce a value".to_string(),
            )
        })
    }

    fn lower_direct_call_rvalue(
        &mut self,
        source: &SourceInfo,
        ty: &Type,
        callee: &CallTarget,
        abi: CallAbi,
        safepoint: bool,
        arguments: (&CallOperands, &[Type]),
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if ty == &Type::Unit {
            return Err(BackendError::InvalidMir(
                "unit-returning call cannot appear in an rvalue".to_string(),
            ));
        }
        let callee_symbol = self.module.call_target_display(callee)?;
        let function = self.module.call_target_function(callee)?;
        let mut llvm_args =
            self.lower_call_arguments(callee, function, abi, arguments, &callee_symbol)?;
        if matches!(abi, CallAbi::Ysa) && self.module.gc_call_needs_result_storage(function) {
            return self.lower_gc_aggregate_call(function, llvm_args, source, &callee_symbol);
        }
        let native_call = matches!(abi, CallAbi::NativeC | CallAbi::NativeCUnsafe);
        let native_unsafe = matches!(abi, CallAbi::NativeCUnsafe);
        let native_return = native_call
            .then(|| {
                self.module
                    .lower_extern_return_abi(ExternAbiKind::NativeC, ty)
            })
            .transpose()?;
        let sret_slot = if let Some(ExternReturnAbi::Indirect { aggregate_ty, .. }) = native_return
        {
            let slot = self
                .builder
                .build_alloca(aggregate_ty, "c_sret_result")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            llvm_args.insert(0, slot.into());
            Some(slot)
        } else {
            None
        };
        if native_call {
            self.begin_native_call(source, native_unsafe)?;
        }
        let call = self
            .builder
            .build_call(function, &llvm_args, "call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if let Some(ExternReturnAbi::Indirect {
            aggregate_ty,
            align,
        }) = native_return
        {
            self.module
                .apply_sret_call_attributes(call, aggregate_ty, align)?;
        }
        if safepoint {
            self.module
                .annotate_safepoint_callsite(call, self.function, source, &callee_symbol);
        }
        if native_call {
            self.end_native_call(native_unsafe)?;
        }
        if let Some(slot) = sret_slot {
            let semantic_ty = self.module.lower_basic_type(ty)?;
            return self
                .builder
                .build_load(semantic_ty, slot, "c_sret_load")
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        let value = call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "non-unit call to `{callee_symbol}` did not produce a value"
            ))
        })?;
        if native_call && matches!(ty, Type::Proc { .. }) {
            let code = value.into_pointer_value();
            let pointer_type = self.context().ptr_type(inkwell::AddressSpace::default());
            let callable_type = self
                .context()
                .struct_type(&[pointer_type.into(), pointer_type.into()], false);
            let callable = self
                .builder
                .build_insert_value(callable_type.get_undef(), code, 0, "c_callback_code")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            let callable = self
                .builder
                .build_insert_value(
                    callable,
                    pointer_type.const_null(),
                    1,
                    "c_callback_environment",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            return Ok(callable.into());
        }
        let expected_ty = self.module.lower_basic_type(ty)?;
        if native_call && matches!(ty, Type::Aggregate(_)) {
            return self.module.reinterpret_aggregate_prefix(
                self.builder,
                value,
                expected_ty,
                "c_return_decode",
            );
        }
        self.coerce_value_to_llvm_type(value, expected_ty)
    }

    pub(super) fn lower_call_arguments(
        &mut self,
        callee: &CallTarget,
        function: FunctionValue<'ctx>,
        abi: CallAbi,
        arguments: (&CallOperands, &[Type]),
        callee_symbol: &str,
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, BackendError> {
        let (args, params) = arguments;
        if matches!(abi, CallAbi::Ysa) {
            let mut llvm_args = args
                .iter()
                .enumerate()
                .map(|(index, operand)| {
                    let param_ty = function
                        .get_nth_param(crate::llvm_index(index, "call argument index")?)
                        .ok_or_else(|| {
                            BackendError::InvalidMir(format!(
                                "missing LLVM param {index} for `{callee_symbol}`"
                            ))
                        })?
                        .get_type();
                    self.lower_operand_with_llvm_type(operand, param_ty)
                        .map(Into::into)
                })
                .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
            if self.module.call_target_uses_gc_hidden_param(callee)? {
                let gc_allocator = self.gc_allocator.ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "call to `{callee_symbol}` requires a hidden GC allocator param"
                    ))
                })?;
                llvm_args.push(gc_allocator.into());
            }
            return Ok(llvm_args);
        }
        let mut llvm_args = Vec::new();
        for (operand, operand_ty) in args.iter().zip(params) {
            if matches!(operand_ty, Type::Proc { .. }) {
                let callable = self
                    .lower_operand_with_type(operand, Some(operand_ty))?
                    .into_struct_value();
                let code = self
                    .builder
                    .build_extract_value(callable, 0, "c_callback_code")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                llvm_args.push(code.into());
                continue;
            }
            match self
                .module
                .lower_extern_param_abi(ExternAbiKind::NativeC, operand_ty)?
            {
                ExternParamAbi::Direct(param_ty) => {
                    llvm_args.push(self.lower_operand_with_llvm_type(operand, param_ty)?.into());
                }
                ExternParamAbi::Split {
                    coercion_ty,
                    field_types,
                } => {
                    let coerced = self
                        .lower_extern_split_arg(
                            operand,
                            operand_ty,
                            coercion_ty,
                            field_types.as_slice(),
                        )?
                        .into_struct_value();
                    for (field_index, field_ty) in field_types.iter().enumerate() {
                        let field = self
                            .builder
                            .build_extract_value(
                                coerced,
                                crate::llvm_index(field_index, "ABI field index")?,
                                "abi_split_arg",
                            )
                            .map_err(|error| BackendError::Llvm(error.to_string()))?;
                        llvm_args.push(self.coerce_value_to_llvm_type(field, *field_ty)?.into());
                    }
                }
            }
        }
        Ok(llvm_args)
    }

    fn lower_not(&mut self, operand: &Operand) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let value = self
            .lower_operand_with_type(operand, Some(&Type::Bool))?
            .into_int_value();
        self.builder
            .build_not(value, "not")
            .map_err(|error| BackendError::Llvm(error.to_string()))
            .map(Into::into)
    }

    fn lower_gc_allocator_value(&self) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let gc_allocator = self.gc_allocator.ok_or_else(|| {
            BackendError::InvalidMir("GC init requires a hidden allocator param".to_string())
        })?;
        let allocator_ty = self.module.allocator_struct_type();
        let value = self
            .builder
            .build_insert_value(
                allocator_ty.get_undef(),
                self.context()
                    .i8_type()
                    .const_int(allocator_tag(AllocatorKind::Gc), false),
                0,
                "allocator_kind",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        let value = self
            .builder
            .build_insert_value(value, gc_allocator, 1, "allocator_state")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(value.into())
    }
}
