//! Arithmetic, comparison, slicing, casting, and checked-trap lowering.

use inkwell::{
    FloatPredicate, IntPredicate,
    values::{BasicValueEnum, IntValue},
};
use std::num::NonZeroU32;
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
            BinaryOp::AddSat | BinaryOp::SubSat | BinaryOp::MulSat => {
                self.lower_saturating_arithmetic(ty, op, lhs, rhs)
            }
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
            | BinaryOp::AddSat
            | BinaryOp::SubSat
            | BinaryOp::MulSat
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
        if matches!(ty, Type::Pointer { .. } | Type::UnknownArray { .. }) && op == CompareOp::Eq {
            let left = self
                .lower_operand_with_type(lhs, Some(ty))?
                .into_pointer_value();
            let right = self
                .lower_operand_with_type(rhs, Some(ty))?
                .into_pointer_value();
            let left_int = self
                .builder
                .build_ptr_to_int(left, self.module.context.i64_type(), "left_ptr_int")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let right_int = self
                .builder
                .build_ptr_to_int(right, self.module.context.i64_type(), "right_ptr_int")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, left_int, right_int, "ptr_eq")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into());
        }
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
                let len = self
                    .builder
                    .build_extract_value(slice, 0, "slice_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_int_value();
                self.check_index_bounds(index, len, "slice index out of bounds")?;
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
            Type::FixedArray { len, .. } => {
                let len_value = self.context().i64_type().const_int(*len, false);
                self.check_index_bounds(index, len_value, "fixed array index out of bounds")?;
                let array_value = self.lower_operand_with_type(slice, Some(&slice_ty))?;
                let array_ty = self.module.lower_basic_type(&slice_ty)?;
                let array_slot = self.entry_alloca(array_ty, "array_index_slot")?;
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

    pub(super) fn check_index_bounds(
        &mut self,
        index: IntValue<'ctx>,
        len: IntValue<'ctx>,
        message: &str,
    ) -> Result<(), BackendError> {
        // Indices use the common 64-bit representation. Unsigned comparison also
        // rejects negative signed indices, which were sign-extended before this check.
        let out_of_bounds = self
            .builder
            .build_int_compare(IntPredicate::UGE, index, len, "index_oob")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(out_of_bounds, message)
    }

    pub(super) fn lower_slice_from_ptr(
        &mut self,
        ty: &Type,
        ptr: &Operand,
        len: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if !matches!(ty, Type::Slice { .. }) {
            return Err(BackendError::InvalidMir(
                "pointer-to-slice result must be a slice".to_string(),
            ));
        }
        let pointer_ty = operand_type(self.function, ptr, self.module.mir)?;
        if !matches!(pointer_ty, Type::UnknownArray { .. }) {
            return Err(BackendError::InvalidMir(
                "pointer-to-slice source must be an unknown-length array".to_string(),
            ));
        }
        let pointer = self
            .lower_operand_with_type(ptr, Some(&pointer_ty))?
            .into_pointer_value();
        let length = self
            .lower_operand_with_type(len, Some(&Type::U64))?
            .into_int_value();
        let nonempty = self
            .builder
            .build_int_compare(
                IntPredicate::NE,
                length,
                length.get_type().const_zero(),
                "slice_nonempty",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let null_pointer = self
            .builder
            .build_is_null(pointer, "slice_null_pointer")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let invalid = self
            .builder
            .build_and(nonempty, null_pointer, "slice_null_nonempty")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(invalid, "non-empty slice requires a non-null pointer")?;
        let slice_ty = self.module.lower_basic_type(ty)?.into_struct_type();
        let value = self
            .builder
            .build_insert_value(slice_ty.get_undef(), length, 0, "slice_insert_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        let value = self
            .builder
            .build_insert_value(value, pointer, 1, "slice_insert_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
        Ok(value.into())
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
            CastKind::FloatFromInt => {
                return self.lower_float_from_int(target_ty, actual_ty, value);
            }
            CastKind::IntFromFloat => {
                return self.lower_int_from_float(target_ty, actual_ty, value);
            }
            CastKind::Float => return self.lower_float_cast(target_ty, actual_ty, value),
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
                },
                Type::Slice {
                    element: actual_element,
                    zero_terminated: actual_zero_terminated,
                    mutable: actual_mutable,
                },
            ) if target_zero_terminated == actual_zero_terminated
                && (!*target_mutable || *actual_mutable)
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

    fn lower_float_from_int(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let float_ty = self.module.lower_basic_type(target_ty)?.into_float_type();
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_int_value();
        let converted = if self.module.is_signed_int(actual_ty) {
            self.builder
                .build_signed_int_to_float(value, float_ty, "float_from_int")
        } else {
            self.builder
                .build_unsigned_int_to_float(value, float_ty, "float_from_int")
        };
        Ok(converted
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    /// Traps unless the value's whole part fits the target, then rounds
    /// toward zero. `fptosi`/`fptoui` alone would produce poison outside the
    /// range. The check reads the value itself, so no libm `trunc` call is
    /// needed: `trunc(v) < high` is `v < high` because `high` is an integer,
    /// and `trunc(v) >= low` is `v > low - 1`. When `low - 1` is not
    /// representable in the source type, no source value lies strictly between
    /// `low - 1` and `low`, so the lower check is `v >= low`.
    fn lower_int_from_float(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let target_int_ty = self.module.integer_type_for(target_ty)?;
        let (low, high) = ysa_sema::float::int_range(target_ty).ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "@intFromFloat target `{}` is not an integer type",
                display_type(target_ty)
            ))
        })?;
        // `low - 1` rounds back to `low` exactly when it is not representable.
        let below = ysa_sema::float::round_to(actual_ty, low - 1.0).map_err(|_| {
            BackendError::InvalidMir(format!(
                "@intFromFloat source `{}` is not a float type",
                display_type(actual_ty)
            ))
        })?;
        let (lower_predicate, lower_bound) = if below < low {
            (FloatPredicate::OGT, below)
        } else {
            (FloatPredicate::OGE, low)
        };
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_float_value();
        let float_ty = value.get_type();
        // Ordered predicates are false for NaN, so NaN traps.
        let above_low = self
            .builder
            .build_float_compare(
                lower_predicate,
                value,
                float_ty.const_float(lower_bound),
                "int_from_float_low",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let below_high = self
            .builder
            .build_float_compare(
                FloatPredicate::OLT,
                value,
                float_ty.const_float(high),
                "int_from_float_high",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let in_range = self
            .builder
            .build_and(above_low, below_high, "int_from_float_in_range")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let out_of_range = self
            .builder
            .build_not(in_range, "int_from_float_out_of_range")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(out_of_range, "@intFromFloat value out of range")?;
        let converted = if self.module.is_signed_int(target_ty) {
            self.builder
                .build_float_to_signed_int(value, target_int_ty, "int_from_float")
        } else {
            self.builder
                .build_float_to_unsigned_int(value, target_int_ty, "int_from_float")
        };
        Ok(converted
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    fn lower_float_cast(
        &mut self,
        target_ty: &Type,
        actual_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let float_ty = self.module.lower_basic_type(target_ty)?.into_float_type();
        let value = self
            .lower_operand_with_type(value, Some(actual_ty))?
            .into_float_value();
        let converted = match (target_ty, actual_ty) {
            (target, actual) if target == actual => return Ok(value.into()),
            (Type::F64, Type::F32) => self.builder.build_float_ext(value, float_ty, "float_ext"),
            (Type::F32, Type::F64) => {
                self.builder
                    .build_float_trunc(value, float_ty, "float_trunc")
            }
            _ => {
                return Err(BackendError::InvalidMir(format!(
                    "@floatCast from `{}` to `{}` reached LLVM lowering",
                    display_type(actual_ty),
                    display_type(target_ty)
                )));
            }
        };
        Ok(converted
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

    fn lower_saturating_arithmetic(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let signed = self.module.is_signed_int(ty);
        match op {
            BinaryOp::AddSat => {
                if signed {
                    self.lower_signed_saturating_add(lhs, rhs)
                } else {
                    self.lower_unsigned_saturating_add(lhs, rhs)
                }
            }
            BinaryOp::SubSat => {
                if signed {
                    self.lower_signed_saturating_sub(lhs, rhs)
                } else {
                    self.lower_unsigned_saturating_sub(lhs, rhs)
                }
            }
            BinaryOp::MulSat => {
                if signed {
                    self.lower_signed_saturating_mul(ty, lhs, rhs)
                } else {
                    self.lower_unsigned_saturating_mul(ty, lhs, rhs)
                }
            }
            other => Err(BackendError::InvalidMir(format!(
                "saturating lowering requested for non-saturating op `{}`",
                op_name(other)
            ))),
        }
    }

    fn lower_signed_saturating_add(
        &mut self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_type = lhs.get_type();
        let zero = int_type.const_int(0, false);
        let sum = self
            .builder
            .build_int_add(lhs, rhs, "sat_add")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let lhs_negative = self
            .builder
            .build_int_compare(IntPredicate::SLT, lhs, zero, "sat_lhs_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let rhs_negative = self
            .builder
            .build_int_compare(IntPredicate::SLT, rhs, zero, "sat_rhs_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let sum_negative = self
            .builder
            .build_int_compare(IntPredicate::SLT, sum, zero, "sat_sum_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let any_negative = self
            .builder
            .build_or(lhs_negative, rhs_negative, "sat_any_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let inputs_positive = self
            .builder
            .build_not(any_negative, "sat_inputs_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overflow_positive = self
            .builder
            .build_and(inputs_positive, sum_negative, "sat_over_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let inputs_negative = self
            .builder
            .build_and(lhs_negative, rhs_negative, "sat_inputs_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let sum_positive = self
            .builder
            .build_not(sum_negative, "sat_sum_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overflow_negative = self
            .builder
            .build_and(inputs_negative, sum_positive, "sat_over_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.select_clamped(sum, overflow_positive, overflow_negative)
    }

    fn lower_signed_saturating_sub(
        &mut self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_type = lhs.get_type();
        let zero = int_type.const_int(0, false);
        let difference = self
            .builder
            .build_int_sub(lhs, rhs, "sat_sub")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let lhs_negative = self
            .builder
            .build_int_compare(IntPredicate::SLT, lhs, zero, "sat_lhs_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let rhs_negative = self
            .builder
            .build_int_compare(IntPredicate::SLT, rhs, zero, "sat_rhs_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result_negative = self
            .builder
            .build_int_compare(IntPredicate::SLT, difference, zero, "sat_res_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let lhs_positive = self
            .builder
            .build_not(lhs_negative, "sat_lhs_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let rhs_positive = self
            .builder
            .build_not(rhs_negative, "sat_rhs_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result_positive = self
            .builder
            .build_not(result_negative, "sat_res_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overflow_positive = self
            .builder
            .build_and(lhs_positive, rhs_negative, "sat_over_pos_a")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overflow_positive = self
            .builder
            .build_and(overflow_positive, result_negative, "sat_over_pos")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overflow_negative = self
            .builder
            .build_and(lhs_negative, rhs_positive, "sat_over_neg_a")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let overflow_negative = self
            .builder
            .build_and(overflow_negative, result_positive, "sat_over_neg")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.select_clamped(difference, overflow_positive, overflow_negative)
    }

    fn lower_unsigned_saturating_add(
        &mut self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_type = lhs.get_type();
        let sum = self
            .builder
            .build_int_add(lhs, rhs, "sat_uadd")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wrapped = self
            .builder
            .build_int_compare(IntPredicate::ULT, sum, lhs, "sat_uadd_wrap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.select_all_ones_when(sum, wrapped, int_type)
    }

    fn lower_unsigned_saturating_sub(
        &mut self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let underflow = self
            .builder
            .build_int_compare(IntPredicate::ULT, lhs, rhs, "sat_usub_under")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let zero = lhs.get_type().const_int(0, false);
        self.builder
            .build_select(underflow, zero, lhs, "sat_usub")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn lower_signed_saturating_mul(
        &mut self,
        ty: &Type,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let wide_bits = width * 2;
        let wide_type =
            self.context()
                .custom_width_int_type(NonZeroU32::new(wide_bits).ok_or_else(|| {
                    BackendError::InvalidMir("saturating multiply width is zero".into())
                })?);
        let wide_type = wide_type.map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wide_lhs = self
            .builder
            .build_int_s_extend(lhs, wide_type, "sat_smul_lhs")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wide_rhs = self
            .builder
            .build_int_s_extend(rhs, wide_type, "sat_smul_rhs")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let product = self
            .builder
            .build_int_mul(wide_lhs, wide_rhs, "sat_smul")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let int_type = lhs.get_type();
        let max = max_signed_constant(int_type);
        let min = min_signed_constant(int_type);
        let wide_max = self
            .builder
            .build_int_s_extend(max, wide_type, "sat_smul_max")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wide_min = self
            .builder
            .build_int_s_extend(min, wide_type, "sat_smul_min")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let above_max = self
            .builder
            .build_int_compare(IntPredicate::SGT, product, wide_max, "sat_smul_high")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let below_min = self
            .builder
            .build_int_compare(IntPredicate::SLT, product, wide_min, "sat_smul_low")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let clamped_high = self
            .builder
            .build_select(above_max, wide_max, product, "sat_smul_clamp_hi")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let clamped = self
            .builder
            .build_select(below_min, wide_min, clamped_high, "sat_smul_clamp_lo")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let truncated = self
            .builder
            .build_int_cast(clamped, int_type, "sat_smul_trunc")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(truncated.into())
    }

    fn lower_unsigned_saturating_mul(
        &mut self,
        ty: &Type,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let wide_bits = width * 2;
        let wide_type =
            self.context()
                .custom_width_int_type(NonZeroU32::new(wide_bits).ok_or_else(|| {
                    BackendError::InvalidMir("saturating multiply width is zero".into())
                })?);
        let wide_type = wide_type.map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wide_lhs = self
            .builder
            .build_int_z_extend(lhs, wide_type, "sat_umul_lhs")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let wide_rhs = self
            .builder
            .build_int_z_extend(rhs, wide_type, "sat_umul_rhs")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let product = self
            .builder
            .build_int_mul(wide_lhs, wide_rhs, "sat_umul")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let int_type = lhs.get_type();
        let all_ones = int_type.const_int(u64::MAX, false);
        let wide_max = self
            .builder
            .build_int_z_extend(all_ones, wide_type, "sat_umul_max")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let above_max = self
            .builder
            .build_int_compare(IntPredicate::UGT, product, wide_max, "sat_umul_high")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let clamped = self
            .builder
            .build_select(above_max, all_ones, product, "sat_umul_clamp")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let truncated = self
            .builder
            .build_int_cast(clamped.into_int_value(), int_type, "sat_umul_trunc")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(truncated.into())
    }

    fn select_clamped(
        &mut self,
        value: IntValue<'ctx>,
        overflow_positive: IntValue<'ctx>,
        overflow_negative: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_type = value.get_type();
        let max = max_signed_constant(int_type);
        let min = min_signed_constant(int_type);
        let clamped_high = self
            .builder
            .build_select(overflow_positive, max, value, "sat_clamp_hi")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let clamped = self
            .builder
            .build_select(overflow_negative, min, clamped_high, "sat_clamp_lo")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        Ok(clamped.into())
    }

    fn select_all_ones_when(
        &mut self,
        value: IntValue<'ctx>,
        saturate: IntValue<'ctx>,
        int_type: inkwell::types::IntType<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let all_ones = int_type.const_int(u64::MAX, false);
        self.builder
            .build_select(saturate, all_ones, value, "sat_uclamp")
            .map_err(|error| BackendError::Llvm(error.to_string()))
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
        self.module.bit_width(ty)?;
        let int_ty = lhs.get_type();
        let rhs = if rhs.get_type() == int_ty {
            rhs
        } else {
            self.builder
                .build_int_z_extend(rhs, int_ty, "rot_zext")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let name = if left { "llvm.fshl" } else { "llvm.fshr" };
        let intrinsic = inkwell::intrinsics::Intrinsic::find(name)
            .and_then(|intrinsic| intrinsic.get_declaration(self.module.module, &[int_ty.into()]))
            .ok_or_else(|| BackendError::Llvm(format!("LLVM intrinsic `{name}` is unavailable")))?;
        // Funnel shifts define the count modulo the width, including zero.
        self.builder
            .build_call(intrinsic, &[lhs.into(), lhs.into(), rhs.into()], "rot")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| BackendError::InvalidMir("rotate intrinsic returned no value".into()))
    }

    pub(super) fn build_checked_trap(
        &mut self,
        condition: IntValue<'ctx>,
        message: &str,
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
        self.emit_checked_failure(message)?;
        self.builder.position_at_end(continue_block);
        Ok(())
    }

    pub(super) fn emit_checked_failure(&self, message: &str) -> Result<(), BackendError> {
        let source = self.current_source_span.and_then(|span| {
            let file = self.function.source.as_ref()?;
            file.text.get(..span.start)?;
            Some(file.display_span(span))
        });
        let location = source.as_deref().unwrap_or("<source unavailable>");
        self.assert_text(&format!(
            "{location}: checked operation failed in {}: {message}\n",
            self.function.name
        ))?;
        self.assert_terminate()?;
        self.builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}

fn max_signed_constant(int_type: inkwell::types::IntType<'_>) -> IntValue<'_> {
    let bits = int_type.get_bit_width();
    if bits >= 64 {
        return int_type.const_int(i64::MAX.cast_unsigned(), false);
    }
    int_type.const_int((1u64 << (bits - 1)) - 1, false)
}

fn min_signed_constant(int_type: inkwell::types::IntType<'_>) -> IntValue<'_> {
    let bits = int_type.get_bit_width();
    if bits >= 64 {
        return int_type.const_int(i64::MIN.cast_unsigned(), false);
    }
    int_type.const_int(1u64 << (bits - 1), false)
}
