//! Arithmetic, comparison, slicing, casting, and checked-trap lowering.

use inkwell::{
    IntPredicate,
    values::{BasicValueEnum, IntValue},
};
use ysa_mir::{CastKind, CompareOp, Operand};
use ysa_sema::{BinaryOp, Type};

use super::{BackendError, FunctionLowerer, display_type, op_name, operand_type};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_binary(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(ty, Type::F32 | Type::F64) {
            return self.lower_float_binary(ty, op, lhs, rhs);
        }
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_int_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_int_value();
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                self.lower_checked_arithmetic(ty, op, lhs, rhs)
            }
            BinaryOp::Div | BinaryOp::Rem => self.lower_checked_division(ty, op, lhs, rhs),
            BinaryOp::FloatAdd
            | BinaryOp::FloatSub
            | BinaryOp::FloatMul
            | BinaryOp::FloatDiv
            | BinaryOp::FloatRem => Err(BackendError::InvalidMir(format!(
                "float binary op `{}` is invalid for integer LLVM lowering",
                op_name(op)
            ))),
            BinaryOp::AddWrap => Ok(self
                .builder
                .build_int_add(lhs, rhs, "add_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::SubWrap => Ok(self
                .builder
                .build_int_sub(lhs, rhs, "sub_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::MulWrap => Ok(self
                .builder
                .build_int_mul(lhs, rhs, "mul_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitAnd => Ok(self
                .builder
                .build_and(lhs, rhs, "band")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitOr => Ok(self
                .builder
                .build_or(lhs, rhs, "bor")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitXor => Ok(self
                .builder
                .build_xor(lhs, rhs, "bxor")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitShl => self.lower_checked_shift(ty, true, lhs, rhs),
            BinaryOp::BitShr => self.lower_checked_shift(ty, false, lhs, rhs),
            BinaryOp::BitRotL => self.lower_rotate(ty, true, lhs, rhs),
            BinaryOp::BitRotR => self.lower_rotate(ty, false, lhs, rhs),
        }
    }

    fn lower_float_binary(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_float_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_float_value();
        let value = match op {
            BinaryOp::FloatAdd => self.builder.build_float_add(lhs, rhs, "fadd"),
            BinaryOp::FloatSub => self.builder.build_float_sub(lhs, rhs, "fsub"),
            BinaryOp::FloatMul => self.builder.build_float_mul(lhs, rhs, "fmul"),
            BinaryOp::FloatDiv => self.builder.build_float_div(lhs, rhs, "fdiv"),
            BinaryOp::FloatRem => self.builder.build_float_rem(lhs, rhs, "frem"),
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Rem
            | BinaryOp::AddWrap
            | BinaryOp::SubWrap
            | BinaryOp::MulWrap
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::BitShl
            | BinaryOp::BitShr
            | BinaryOp::BitRotL
            | BinaryOp::BitRotR => {
                return Err(BackendError::InvalidMir(format!(
                    "float binary op `{}` is invalid for LLVM lowering",
                    op_name(op)
                )));
            }
        };
        value
            .map_err(|error| BackendError::Llvm(error.to_string()))
            .map(Into::into)
    }

    pub(super) fn lower_compare(
        &mut self,
        ty: &Type,
        op: CompareOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(ty, Type::F32 | Type::F64) {
            let lhs = self
                .lower_operand_with_type(lhs, Some(ty))?
                .into_float_value();
            let rhs = self
                .lower_operand_with_type(rhs, Some(ty))?
                .into_float_value();
            let predicate = match op {
                CompareOp::FloatLt => inkwell::FloatPredicate::OLT,
                CompareOp::FloatLe => inkwell::FloatPredicate::OLE,
                CompareOp::FloatEq => inkwell::FloatPredicate::OEQ,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    return Err(BackendError::InvalidMir(
                        "plain comparison op is invalid for float LLVM lowering".to_string(),
                    ));
                }
            };
            return Ok(self
                .builder
                .build_float_compare(predicate, lhs, rhs, "fcmp")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into());
        }
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_int_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_int_value();
        let predicate = if self.module.is_signed_int(ty) {
            match op {
                CompareOp::Lt => inkwell::IntPredicate::SLT,
                CompareOp::Le => inkwell::IntPredicate::SLE,
                CompareOp::Eq => inkwell::IntPredicate::EQ,
                CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                    return Err(BackendError::InvalidMir(
                        "float comparison op is invalid for integer LLVM lowering".to_string(),
                    ));
                }
            }
        } else {
            match op {
                CompareOp::Lt => inkwell::IntPredicate::ULT,
                CompareOp::Le => inkwell::IntPredicate::ULE,
                CompareOp::Eq => inkwell::IntPredicate::EQ,
                CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                    return Err(BackendError::InvalidMir(
                        "float comparison op is invalid for integer LLVM lowering".to_string(),
                    ));
                }
            }
        };
        Ok(self
            .builder
            .build_int_compare(predicate, lhs, rhs, "cmp")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    pub(super) fn lower_slice_index(
        &mut self,
        element_ty: &Type,
        slice: &Operand,
        index: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let slice_ty = operand_type(self.function, slice, self.module.mir)?;
        let index = self
            .lower_operand_with_type(index, Some(&Type::U64))?
            .into_int_value();
        let element_type = self.module.lower_basic_type(element_ty)?;
        let element_ptr = match &slice_ty {
            Type::Slice { .. } => {
                let slice = self
                    .lower_operand_with_type(slice, Some(&slice_ty))?
                    .into_struct_value();
                let ptr = self
                    .builder
                    .build_extract_value(slice, 1, "slice_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_pointer_value();
                // SAFETY: the emitted bounds trap proves `index < slice.len` before this GEP, and
                // the pointer is the data pointer paired with that length.
                unsafe {
                    self.builder
                        .build_in_bounds_gep(element_type, ptr, &[index], "slice_index_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            Type::UnknownArray { .. } => {
                let ptr = self
                    .lower_operand_with_type(slice, Some(&slice_ty))?
                    .into_pointer_value();
                // SAFETY: semantic analysis requires unknown-array pointers to reference an array
                // allocation; the caller supplies the checked index used for this element GEP.
                unsafe {
                    self.builder
                        .build_in_bounds_gep(element_type, ptr, &[index], "unknown_array_index_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            Type::FixedArray { .. } => {
                let array_value = self.lower_operand_with_type(slice, Some(&slice_ty))?;
                let array_ty = self.module.lower_basic_type(&slice_ty)?;
                let array_slot = self
                    .builder
                    .build_alloca(array_ty, "array_index_slot")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.builder
                    .build_store(array_slot, array_value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                // SAFETY: the emitted bounds trap proves the index is below the fixed-array length;
                // the leading zero indexes the alloca containing that exact array value.
                unsafe {
                    self.builder
                        .build_in_bounds_gep(
                            array_ty,
                            array_slot,
                            &[self.context().i64_type().const_zero(), index],
                            "array_index_ptr",
                        )
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            _ => {
                return Err(BackendError::InvalidMir(
                    "index requires a slice, fixed array, or unknown-length array operand"
                        .to_string(),
                ));
            }
        };
        self.builder
            .build_load(element_type, element_ptr, "slice_index_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    pub(super) fn lower_slice_range(
        &mut self,
        ty: &Type,
        slice: &Operand,
        start: &Operand,
        end: Option<&Operand>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Type::Slice { element, .. } = ty else {
            return Err(BackendError::InvalidMir(
                "slice range result must be a slice".to_string(),
            ));
        };
        let slice_ty = operand_type(self.function, slice, self.module.mir)?;
        if !matches!(slice_ty, Type::Slice { .. }) {
            return Err(BackendError::InvalidMir(
                "slice range requires a slice operand".to_string(),
            ));
        }
        let slice = self
            .lower_operand_with_type(slice, Some(&slice_ty))?
            .into_struct_value();
        let len = self
            .builder
            .build_extract_value(slice, 0, "range_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let ptr = self
            .builder
            .build_extract_value(slice, 1, "range_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let start = self
            .lower_operand_with_type(start, Some(&Type::U64))?
            .into_int_value();
        let end = match end {
            Some(end) => self
                .lower_operand_with_type(end, Some(&Type::U64))?
                .into_int_value(),
            None => len,
        };
        let start_after_end = self
            .builder
            .build_int_compare(IntPredicate::UGT, start, end, "range_start_after_end")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(start_after_end, "slice range start after end")?;
        let end_oob = self
            .builder
            .build_int_compare(IntPredicate::UGT, end, len, "range_end_oob")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(end_oob, "slice range out of bounds")?;
        let range_len = self
            .builder
            .build_int_sub(end, start, "range_result_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let element_ty = self.module.lower_basic_type(element)?;
        // SAFETY: traps above prove `start <= end <= len`; `ptr` is the data pointer paired with
        // `len`, so the range start is within or one-past the allocation.
        let range_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_ty, ptr, &[start], "range_result_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let slice_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let mut value = slice_ty.get_undef();
        value = self
            .builder
            .build_insert_value(value, range_len, 0, "range_insert_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        value = self
            .builder
            .build_insert_value(value, range_ptr, 1, "range_insert_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(value.into())
    }

    pub(super) fn lower_cast(
        &mut self,
        kind: CastKind,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match kind {
            CastKind::Int => return self.lower_int_cast(target_ty, actual_ty, value),
            CastKind::Truncate => return self.lower_truncate(target_ty, actual_ty, value),
            CastKind::CVarArg => return self.lower_c_var_arg(target_ty, actual_ty, value),
            CastKind::Ptr => {}
        }
        match (target_ty, actual_ty) {
            (target, actual) if target == actual => {
                self.lower_operand_with_type(value, Some(actual))
            }
            (
                Type::UnknownArray {
                    element: target_element,
                    zero_terminated: target_zero_terminated,
                    mutable: target_mutable,
                    gc_managed: target_gc_managed,
                    allocator: target_allocator,
                },
                Type::Slice {
                    element: actual_element,
                    zero_terminated: actual_zero_terminated,
                    mutable: actual_mutable,
                    gc_managed: actual_gc_managed,
                    allocator: actual_allocator,
                },
            ) if target_zero_terminated == actual_zero_terminated
                && (!*target_mutable || *actual_mutable)
                && target_gc_managed == actual_gc_managed
                && target_allocator
                    .is_none_or(|allocator| Some(allocator) == *actual_allocator)
                && target_element == actual_element =>
            {
                let slice = self
                    .lower_operand_with_type(value, Some(actual_ty))?
                    .into_struct_value();
                Ok(self
                    .builder
                    .build_extract_value(slice, 1, "as_unknown_array")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?)
            }
            (Type::Pointer { .. }, Type::Pointer { .. })
            | (Type::Pointer { .. }, Type::UnknownArray { .. })
            | (Type::UnknownArray { .. }, Type::Pointer { .. })
            | (Type::Slice { .. }, Type::Slice { .. })
            | (Type::UnknownArray { .. }, Type::UnknownArray { .. }) => {
                self.lower_operand_with_type(value, Some(actual_ty))
            }
            _ => Err(BackendError::InvalidMir(format!(
                "LLVM @ptrCast conversion from `{}` to `{}` is not implemented",
                display_type(actual_ty),
                display_type(target_ty)
            ))),
        }
    }

    fn lower_c_var_arg(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(target_ty, Type::I32)
            && matches!(
                actual_ty,
                Type::Bool | Type::I8 | Type::U8 | Type::I16 | Type::U16 | Type::ConstInt
            )
        {
            return self.lower_int_cast(target_ty, actual_ty, value);
        }
        if matches!(target_ty, Type::F64) && matches!(actual_ty, Type::F32 | Type::ConstFloat) {
            let value = self
                .lower_operand_with_type(value, Some(actual_ty))?
                .into_float_value();
            return self
                .builder
                .build_float_ext(value, self.context().f64_type(), "c_var_arg_fpext")
                .map(Into::into)
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        self.lower_operand_with_type(value, Some(actual_ty))
    }

    fn lower_int_cast(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let target_int_ty = self.module.integer_type_for(target_ty)?;
        let target_bits = self.module.bit_width(target_ty)?;
        let actual_bits = self.module.bit_width(actual_ty)?;
        let target_signed = self.module.is_signed_int(target_ty);
        let actual_signed = self.module.is_signed_int(actual_ty);
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_int_value();

        if actual_signed && !target_signed {
            let zero = value.get_type().const_zero();
            let negative = self
                .builder
                .build_int_compare(IntPredicate::SLT, value, zero, "intcast_negative")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(negative, "@intCast value out of range")?;
        }

        if target_bits < actual_bits {
            let casted = self
                .builder
                .build_int_cast(value, target_int_ty, "intcast_narrow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let actual_int_ty = self.module.integer_type_for(actual_ty)?;
            let roundtrip = if target_signed {
                self.builder
                    .build_int_s_extend(casted, actual_int_ty, "intcast_roundtrip")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            } else {
                self.builder
                    .build_int_z_extend(casted, actual_int_ty, "intcast_roundtrip")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            };
            let changed = self
                .builder
                .build_int_compare(IntPredicate::NE, value, roundtrip, "intcast_changed")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(changed, "@intCast value out of range")?;
            return Ok(casted.into());
        }

        if target_bits == actual_bits && !actual_signed && target_signed {
            let max = (1_u64 << (target_bits - 1)) - 1;
            let max = value.get_type().const_int(max, false);
            let too_large = self
                .builder
                .build_int_compare(IntPredicate::UGT, value, max, "intcast_too_large")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(too_large, "@intCast value out of range")?;
        }

        let casted = if target_bits > actual_bits {
            if actual_signed {
                self.builder
                    .build_int_s_extend(value, target_int_ty, "intcast_extend")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            } else {
                self.builder
                    .build_int_z_extend(value, target_int_ty, "intcast_extend")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
            }
        } else {
            self.builder
                .build_int_cast(value, target_int_ty, "intcast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok(casted.into())
    }

    fn lower_truncate(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let target_int_ty = self.module.integer_type_for(target_ty)?;
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_int_value();
        Ok(self
            .builder
            .build_int_cast(value, target_int_ty, "truncate")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    fn lower_checked_arithmetic(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let intrinsic = self.module.get_or_declare_overflow_intrinsic(ty, op)?;
        let call = self
            .builder
            .build_call(intrinsic, &[lhs.into(), rhs.into()], "checked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| BackendError::InvalidMir("overflow intrinsic returned no value".into()))?
            .into_struct_value();
        let value = self
            .builder
            .build_extract_value(result, 0, "value")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let overflow = self
            .builder
            .build_extract_value(result, 1, "overflow")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        self.build_checked_trap(overflow, &format!("checked overflow in `{}`", op_name(op)))?;
        Ok(value.into())
    }

    fn lower_checked_division(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_ty = self.module.integer_type_for(ty)?;
        let is_zero = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                rhs,
                int_ty.const_zero(),
                "is_zero",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(is_zero, &format!("divide by zero in `{}`", op_name(op)))?;

        if self.module.is_signed_int(ty) {
            let min_value = int_ty.const_int(1_u64 << (self.module.bit_width(ty)? - 1), false);
            let neg_one = int_ty.const_all_ones();
            let lhs_is_min = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, lhs, min_value, "lhs_is_min")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let rhs_is_neg_one = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, rhs, neg_one, "rhs_is_neg_one")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let overflow = self
                .builder
                .build_and(lhs_is_min, rhs_is_neg_one, "div_overflow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(
                overflow,
                &format!("checked arithmetic overflow in `{}`", op_name(op)),
            )?;
        }

        let value = match op {
            BinaryOp::Div => {
                if self.module.is_signed_int(ty) {
                    self.builder
                        .build_int_signed_div(lhs, rhs, "sdiv")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                } else {
                    self.builder
                        .build_int_unsigned_div(lhs, rhs, "udiv")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            BinaryOp::Rem => {
                if self.module.is_signed_int(ty) {
                    self.builder
                        .build_int_signed_rem(lhs, rhs, "srem")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                } else {
                    self.builder
                        .build_int_unsigned_rem(lhs, rhs, "urem")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "non-division op `{}` reached division lowering",
                    op_name(other)
                )));
            }
        };
        Ok(value.into())
    }

    fn lower_checked_shift(
        &mut self,
        ty: &Type,
        left: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let shift_ty = lhs.get_type();
        let rhs = if rhs.get_type() == shift_ty {
            rhs
        } else {
            self.builder
                .build_int_z_extend(rhs, shift_ty, "shift_zext")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let invalid = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::UGE,
                rhs,
                shift_ty.const_int(u64::from(width), false),
                "shift_out_of_range",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(invalid, "shift count out of range")?;
        let value = if left {
            self.builder
                .build_left_shift(lhs, rhs, "shl")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else if self.module.is_signed_int(ty) {
            self.builder
                .build_right_shift(lhs, rhs, true, "ashr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else {
            self.builder
                .build_right_shift(lhs, rhs, false, "lshr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok(value.into())
    }

    fn lower_rotate(
        &mut self,
        ty: &Type,
        left: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let int_ty = lhs.get_type();
        let mask = int_ty.const_int(u64::from(width - 1), false);
        let rhs = if rhs.get_type() == int_ty {
            rhs
        } else {
            self.builder
                .build_int_z_extend(rhs, int_ty, "rot_zext")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let amount = self
            .builder
            .build_and(rhs, mask, "rot_masked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let inv = self
            .builder
            .build_int_sub(int_ty.const_int(u64::from(width), false), amount, "rot_inv")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let (a, b) = if left { (amount, inv) } else { (inv, amount) };
        let lhs_a = self
            .builder
            .build_left_shift(lhs, a, "rot_a")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let lhs_b = self
            .builder
            .build_right_shift(lhs, b, false, "rot_b")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_or(lhs_a, lhs_b, "rot")
            .map_err(|error| BackendError::Llvm(error.to_string()))
            .map(Into::into)
    }

    pub(super) fn build_checked_trap(
        &mut self,
        condition: IntValue<'ctx>,
        _message: &str,
    ) -> Result<(), BackendError> {
        let trap_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "checked_trap");
        let continue_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "checked_continue");
        self.builder
            .build_conditional_branch(condition, trap_block, continue_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(trap_block);
        let trap = self.module.get_or_declare_trap();
        self.builder
            .build_call(trap, &[], "trap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(continue_block);
        Ok(())
    }
}
