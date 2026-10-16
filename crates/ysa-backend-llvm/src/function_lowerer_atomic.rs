//! LLVM lowering for validated explicit atomic operations.

use inkwell::{
    AtomicOrdering, AtomicRMWBinOp,
    values::{BasicValue, BasicValueEnum, PointerValue},
};
use ysa_mir::{AtomicRmwOp, Operand};
use ysa_sema::{MemoryOrder, Type};

use super::{BackendError, FunctionLowerer};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_atomic_rvalue(
        &mut self,
        rvalue: &ysa_mir::Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            ysa_mir::Rvalue::AtomicInit { ty, value, .. } => self.lower_atomic_init(ty, value),
            ysa_mir::Rvalue::AtomicLoad {
                ty, pointer, order, ..
            } => self.lower_atomic_load(ty, pointer, *order),
            ysa_mir::Rvalue::AtomicStore {
                ty,
                pointer,
                value,
                order,
                ..
            } => self.lower_atomic_store(ty, pointer, value, *order),
            ysa_mir::Rvalue::AtomicRmw {
                ty,
                pointer,
                op,
                value,
                order,
                ..
            } => self.lower_atomic_rmw(ty, pointer, *op, value, *order),
            ysa_mir::Rvalue::AtomicCompareExchange {
                ty,
                pointer,
                expected,
                desired,
                success,
                failure,
                ..
            } => self
                .lower_atomic_compare_exchange(ty, pointer, expected, desired, *success, *failure),
            _ => Err(BackendError::InvalidMir(
                "non-atomic rvalue reached atomic LLVM lowering".into(),
            )),
        }
    }

    pub(super) fn lower_atomic_init(
        &mut self,
        atomic_ty: &Type,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Type::Atomic(inner) = atomic_ty else {
            return Err(BackendError::InvalidMir(
                "atomic initialization has a non-atomic result type".into(),
            ));
        };
        self.lower_atomic_storage_operand(value, inner)
    }

    pub(super) fn lower_atomic_load(
        &mut self,
        ty: &Type,
        pointer: &Operand,
        order: MemoryOrder,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let pointer = self.lower_atomic_pointer(pointer)?;
        let storage_ty = self.atomic_storage_type(ty)?;
        let loaded = self
            .builder
            .build_load(storage_ty, pointer, "atomic_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        loaded
            .as_instruction_value()
            .ok_or_else(|| BackendError::Llvm("atomic load did not produce an instruction".into()))?
            .set_atomic_ordering(llvm_atomic_order(order))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.atomic_storage_to_value(loaded, ty)
    }

    pub(super) fn lower_atomic_store(
        &mut self,
        ty: &Type,
        pointer: &Operand,
        value: &Operand,
        order: MemoryOrder,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let pointer = self.lower_atomic_pointer(pointer)?;
        let value = self.lower_atomic_storage_operand(value, ty)?;
        if let Type::Pointer { .. } = ty {
            self.publish_gc_edge(pointer, value.into_pointer_value())?;
        }
        self.builder
            .build_store(pointer, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .set_atomic_ordering(llvm_atomic_order(order))
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().struct_type(&[], false).const_zero().into())
    }

    pub(super) fn lower_atomic_rmw(
        &mut self,
        ty: &Type,
        pointer: &Operand,
        op: AtomicRmwOp,
        value: &Operand,
        order: MemoryOrder,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let pointer = self.lower_atomic_pointer(pointer)?;
        let value = self.lower_atomic_storage_operand(value, ty)?;
        if matches!(ty, Type::Pointer { .. }) {
            self.publish_gc_edge(pointer, value.into_pointer_value())?;
            return self.lower_atomic_pointer_exchange(pointer, op, value, order);
        }
        let previous = self
            .builder
            .build_atomicrmw(
                llvm_atomic_rmw_op(op),
                pointer,
                value.into_int_value(),
                llvm_atomic_order(order),
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.atomic_storage_to_value(previous.into(), ty)
    }

    pub(super) fn lower_atomic_compare_exchange(
        &mut self,
        ty: &Type,
        pointer: &Operand,
        expected: &Operand,
        desired: &Operand,
        success: MemoryOrder,
        failure: MemoryOrder,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let pointer = self.lower_atomic_pointer(pointer)?;
        let expected = self.lower_atomic_storage_operand(expected, ty)?;
        let desired = self.lower_atomic_storage_operand(desired, ty)?;
        if let Type::Pointer { .. } = ty {
            // Publish before the CAS can expose the edge. A failed CAS can retain
            // the desired allocation until the current collection completes.
            self.publish_gc_edge(pointer, desired.into_pointer_value())?;
        }
        let result = self
            .builder
            .build_cmpxchg(
                pointer,
                expected,
                desired,
                llvm_atomic_order(success),
                llvm_atomic_order(failure),
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let previous = self
            .builder
            .build_extract_value(result, 0, "cmpxchg_previous")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.atomic_storage_to_value(previous, ty)
    }

    fn lower_atomic_pointer(
        &mut self,
        operand: &Operand,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let value = self.lower_operand(operand)?;
        if !value.is_pointer_value() {
            return Err(BackendError::InvalidMir(
                "atomic operation pointer operand is not a pointer".into(),
            ));
        }
        Ok(value.into_pointer_value())
    }

    fn atomic_storage_type(
        &self,
        ty: &Type,
    ) -> Result<inkwell::types::BasicTypeEnum<'ctx>, BackendError> {
        if matches!(ty, Type::Bool) {
            Ok(self.context().i8_type().into())
        } else {
            self.module.lower_basic_type(ty)
        }
    }

    fn lower_atomic_storage_operand(
        &mut self,
        operand: &Operand,
        ty: &Type,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let value = self.lower_operand_with_type(operand, Some(ty))?;
        if matches!(ty, Type::Bool) {
            return self
                .builder
                .build_int_z_extend(
                    value.into_int_value(),
                    self.context().i8_type(),
                    "atomic_bool_storage",
                )
                .map(Into::into)
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        Ok(value)
    }

    fn atomic_storage_to_value(
        &mut self,
        value: BasicValueEnum<'ctx>,
        ty: &Type,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if matches!(ty, Type::Bool) {
            return self
                .builder
                .build_int_truncate(
                    value.into_int_value(),
                    self.context().bool_type(),
                    "atomic_bool_value",
                )
                .map(Into::into)
                .map_err(|error| BackendError::Llvm(error.to_string()));
        }
        Ok(value)
    }

    fn lower_atomic_pointer_exchange(
        &mut self,
        storage: PointerValue<'ctx>,
        op: AtomicRmwOp,
        value: BasicValueEnum<'ctx>,
        order: MemoryOrder,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if op != AtomicRmwOp::Exchange {
            return Err(BackendError::InvalidMir(
                "only exchange is valid for atomic pointer values".into(),
            ));
        }
        let int_ty = self.module.pointer_sized_int_type()?;
        let value = self
            .builder
            .build_ptr_to_int(value.into_pointer_value(), int_ty, "atomic_ptr_to_int")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let previous = self
            .builder
            .build_atomicrmw(
                AtomicRMWBinOp::Xchg,
                storage,
                value,
                llvm_atomic_order(order),
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_int_to_ptr(
                previous,
                self.context().ptr_type(inkwell::AddressSpace::default()),
                "atomic_int_to_ptr",
            )
            .map(Into::into)
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    /// Dispatches a volatile access rvalue.
    pub(super) fn lower_volatile_rvalue(
        &mut self,
        rvalue: &ysa_mir::Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            ysa_mir::Rvalue::VolatileLoad { ty, pointer, .. } => {
                self.lower_volatile_load(ty, pointer)
            }
            ysa_mir::Rvalue::VolatileStore {
                ty, pointer, value, ..
            } => self.lower_volatile_store(ty, pointer, value),
            _ => Err(BackendError::InvalidMir(
                "memory evaluator received an incompatible rvalue".into(),
            )),
        }
    }

    /// Lowers a volatile load; the access is marked `volatile` so LLVM keeps
    /// it exactly where source order places it.
    pub(super) fn lower_volatile_load(
        &mut self,
        ty: &Type,
        pointer: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let pointer = self.lower_atomic_pointer(pointer)?;
        let storage_ty = self.module.lower_basic_type(ty)?;
        let loaded = self
            .builder
            .build_load(storage_ty, pointer, "volatile_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let instruction = loaded.as_instruction_value().ok_or_else(|| {
            BackendError::Llvm("volatile load did not produce an instruction".into())
        })?;
        if self.module.module_uses_gc() && matches!(ty, Type::Pointer { .. }) {
            instruction
                .set_atomic_ordering(AtomicOrdering::Acquire)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        instruction
            .set_volatile(true)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(loaded)
    }

    /// Lowers a volatile store.
    pub(super) fn lower_volatile_store(
        &mut self,
        ty: &Type,
        pointer: &Operand,
        value: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let pointer = self.lower_atomic_pointer(pointer)?;
        let value = self.lower_operand_with_type(value, Some(ty))?;
        if let Type::Pointer { .. } = ty {
            self.publish_gc_edge(pointer, value.into_pointer_value())?;
        }
        let store = self
            .builder
            .build_store(pointer, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        if self.module.module_uses_gc() && matches!(ty, Type::Pointer { .. }) {
            store
                .set_atomic_ordering(AtomicOrdering::Release)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        store
            .set_volatile(true)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(self.context().struct_type(&[], false).const_zero().into())
    }
}

fn llvm_atomic_order(order: MemoryOrder) -> AtomicOrdering {
    match order {
        MemoryOrder::Relaxed => AtomicOrdering::Monotonic,
        MemoryOrder::Acquire => AtomicOrdering::Acquire,
        MemoryOrder::Release => AtomicOrdering::Release,
        MemoryOrder::AcqRel => AtomicOrdering::AcquireRelease,
        MemoryOrder::SeqCst => AtomicOrdering::SequentiallyConsistent,
    }
}

fn llvm_atomic_rmw_op(op: AtomicRmwOp) -> AtomicRMWBinOp {
    match op {
        AtomicRmwOp::Exchange => AtomicRMWBinOp::Xchg,
        AtomicRmwOp::Add => AtomicRMWBinOp::Add,
        AtomicRmwOp::Sub => AtomicRMWBinOp::Sub,
        AtomicRmwOp::And => AtomicRMWBinOp::And,
        AtomicRmwOp::Or => AtomicRMWBinOp::Or,
        AtomicRmwOp::Xor => AtomicRMWBinOp::Xor,
    }
}
