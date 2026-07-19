//! Exhaustive MIR rvalue dispatch for LLVM function lowering.
use std::sync::Arc;

use inkwell::{
    types::{BasicMetadataTypeEnum, BasicType},
    values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue},
};
use ysa_mir::{CallAbi, CallOperands, CallTarget, Operand, Rvalue, SourceInfo};
use ysa_sema::{AllocatorKind, Type};

use super::{
    BackendError, ExternAbiKind, ExternParamAbi, FunctionLowerer, aggregate_key, allocator_tag,
    llvm_struct_type, lower_variant_value, mir_struct_shape, operand_type,
};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            Rvalue::Use { operand, ty, .. } => self.lower_use(operand, ty, expected_ty),
            Rvalue::AtomicInit { .. }
            | Rvalue::AtomicLoad { .. }
            | Rvalue::AtomicStore { .. }
            | Rvalue::AtomicRmw { .. }
            | Rvalue::AtomicCompareExchange { .. } => self.lower_atomic_rvalue(rvalue),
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
            } => {
                let variant_ty = match expected_ty {
                    Some(Type::Option(inner)) if matches!(ty, Type::Option(_)) => {
                        Type::Option(Arc::clone(inner))
                    }
                    _ => ty.clone(),
                };
                lower_variant_value(self, &variant_ty, *variant_index, payload.as_ref())
            }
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
            Rvalue::MemCopy {
                dst, src, count, ..
            } => self.lower_mem_copy(dst, src, count.as_ref()),
            Rvalue::MemSet { dst, value, .. } => self.lower_mem_set(dst, value),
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
            } => self.lower_direct_call_rvalue(source, ty, callee, *abi, *safepoint, args),
            Rvalue::CallPtr {
                ty,
                callee,
                params,
                return_type,
                args,
                ..
            } => self.lower_indirect_call(ty, callee, params, return_type, args),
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
        let key = aggregate_key(aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "aggregate `{}` has unresolved semantic identity",
                aggregate.name
            ))
        })?;
        let struct_ty = self
            .module
            .struct_types
            .get(&key)
            .copied()
            .or_else(|| llvm_struct_type(&self.module.struct_types, aggregate))
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing LLVM struct type for `{}`",
                    aggregate.name
                ))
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
        let callee_value = self.lower_operand(callee)?.into_pointer_value();
        let llvm_args = args
            .iter()
            .zip(params.iter())
            .map(|(arg, param)| {
                let param_ty = self.module.lower_basic_type(&param.ty)?;
                self.lower_operand_with_llvm_type(arg, param_ty)
                    .map(Into::into)
            })
            .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
        let call = self
            .builder
            .build_indirect_call(fn_type, callee_value, &llvm_args, "call_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if ty == &Type::Unit {
            return Ok(self.context().struct_type(&[], false).get_undef().into());
        }
        let value = call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir("non-unit indirect call did not produce a value".to_string())
        })?;
        let expected_ty = self.module.lower_basic_type(ty)?;
        self.coerce_value_to_llvm_type(value, expected_ty)
    }

    fn lower_direct_call_rvalue(
        &mut self,
        source: &SourceInfo,
        ty: &Type,
        callee: &CallTarget,
        abi: CallAbi,
        safepoint: bool,
        args: &CallOperands,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if ty == &Type::Unit {
            return Err(BackendError::InvalidMir(
                "unit-returning call cannot appear in an rvalue".to_string(),
            ));
        }
        let callee_symbol = self.module.call_target_display(callee)?;
        let function = self.module.call_target_function(callee)?;
        let llvm_args = self.lower_call_arguments(callee, function, abi, args, &callee_symbol)?;
        let native_call = matches!(abi, CallAbi::NativeC | CallAbi::NativeCUnsafe);
        let native_unsafe = matches!(abi, CallAbi::NativeCUnsafe);
        if native_call {
            self.begin_native_call(source, native_unsafe)?;
        }
        let call = self
            .builder
            .build_call(function, &llvm_args, "call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if safepoint {
            self.module
                .annotate_safepoint_callsite(call, self.function, source, &callee_symbol);
        }
        if native_call {
            self.end_native_call(native_unsafe)?;
        }
        let value = call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "non-unit call to `{callee_symbol}` did not produce a value"
            ))
        })?;
        let expected_ty = self.module.lower_basic_type(ty)?;
        self.coerce_value_to_llvm_type(value, expected_ty)
    }

    pub(super) fn lower_call_arguments(
        &mut self,
        callee: &CallTarget,
        function: FunctionValue<'ctx>,
        abi: CallAbi,
        args: &CallOperands,
        callee_symbol: &str,
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, BackendError> {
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
        for operand in args {
            let operand_ty = operand_type(self.function, operand, self.module.mir)?;
            match self
                .module
                .lower_extern_param_abi(ExternAbiKind::NativeC, &operand_ty)?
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
                            &operand_ty,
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
