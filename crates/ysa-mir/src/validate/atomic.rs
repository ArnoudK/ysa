//! Atomic rvalue validation and memory-order rules.

use super::{
    AtomicRmwOp, BasicBlockId, MemoryOrder, MirFunction, MirModule, MirValidationError, Operand,
    Rvalue, Span, Type, block_error, mir_types_compatible, validate_operand,
    validate_operand_has_type, validate_operands,
};
pub(crate) fn validate_atomic_rvalue(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    value: &Rvalue,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    match value {
        Rvalue::AtomicInit { ty, value, .. } => {
            let Type::Atomic(inner) = ty else {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "atomic initialization result must have an atomic type",
                ));
            };
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, inner, span)
        }
        Rvalue::AtomicLoad {
            ty, pointer, order, ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, false, span)?;
            validate_atomic_load_order(module, function, block, *order, span)
        }
        Rvalue::AtomicStore {
            ty,
            pointer,
            value,
            order,
            ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, true, span)?;
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, ty, span)?;
            validate_atomic_store_order(module, function, block, *order, span)
        }
        Rvalue::AtomicRmw {
            ty,
            pointer,
            op,
            value,
            ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, true, span)?;
            validate_operand(module, function, block, value, span)?;
            validate_operand_has_type(module, function, block, value, ty, span)?;
            if !atomic_rmw_type_supported(*op, ty) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    format!("atomic {op:?} does not support `{}`", ty.display()),
                ));
            }
            Ok(())
        }
        Rvalue::AtomicCompareExchange {
            ty,
            pointer,
            expected,
            desired,
            success,
            failure,
            ..
        } => {
            validate_atomic_pointer(module, function, block, pointer, ty, true, span)?;
            validate_operands(module, function, block, &[expected, desired], span)?;
            validate_operand_has_type(module, function, block, expected, ty, span)?;
            validate_operand_has_type(module, function, block, desired, ty, span)?;
            if !valid_compare_exchange_failure_order(*success, *failure) {
                return Err(block_error(
                    module,
                    function,
                    block,
                    span,
                    "compare-exchange failure ordering is invalid or stronger than success",
                ));
            }
            Ok(())
        }
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            "non-atomic rvalue reached atomic validation",
        )),
    }
}

pub(crate) fn validate_atomic_load_order(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    order: MemoryOrder,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if matches!(order, MemoryOrder::Release | MemoryOrder::AcqRel) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "atomic load cannot use release or acquire-release ordering",
        ));
    }
    Ok(())
}

pub(crate) fn validate_atomic_store_order(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    order: MemoryOrder,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    if matches!(order, MemoryOrder::Acquire | MemoryOrder::AcqRel) {
        return Err(block_error(
            module,
            function,
            block,
            span,
            "atomic store cannot use acquire or acquire-release ordering",
        ));
    }
    Ok(())
}

pub(crate) fn validate_atomic_pointer(
    module: &MirModule,
    function: &MirFunction,
    block: BasicBlockId,
    pointer: &Operand,
    value_ty: &Type,
    require_mutable: bool,
    span: Option<Span>,
) -> Result<(), MirValidationError> {
    validate_operand(module, function, block, pointer, span)?;
    let pointer_ty = module
        .operand_type(function, pointer)
        .map_err(|error| block_error(module, function, block, span, error.message))?;
    match pointer_ty {
        Type::Pointer {
            pointee, mutable, ..
        } if !require_mutable || mutable => match pointee.as_ref() {
            Type::Atomic(inner) if mir_types_compatible(value_ty, inner) => Ok(()),
            Type::Atomic(inner) => Err(block_error(
                module,
                function,
                block,
                span,
                format!(
                    "atomic pointer contains `{}`, but operation uses `{}`",
                    inner.display(),
                    value_ty.display()
                ),
            )),
            _ => Err(block_error(
                module,
                function,
                block,
                span,
                "atomic operation pointer must point to atomic storage",
            )),
        },
        _ => Err(block_error(
            module,
            function,
            block,
            span,
            if require_mutable {
                "atomic mutation requires a mutable pointer"
            } else {
                "atomic load requires a pointer"
            },
        )),
    }
}

pub(crate) fn atomic_rmw_type_supported(op: AtomicRmwOp, ty: &Type) -> bool {
    let integer = matches!(
        ty,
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
    );
    match op {
        AtomicRmwOp::Exchange => integer || matches!(ty, Type::Bool | Type::Pointer { .. }),
        AtomicRmwOp::Add | AtomicRmwOp::Sub => integer,
        AtomicRmwOp::And | AtomicRmwOp::Or | AtomicRmwOp::Xor => {
            integer || matches!(ty, Type::Bool)
        }
    }
}

pub(crate) fn valid_compare_exchange_failure_order(
    success: MemoryOrder,
    failure: MemoryOrder,
) -> bool {
    match failure {
        MemoryOrder::Release | MemoryOrder::AcqRel => false,
        MemoryOrder::Relaxed => true,
        MemoryOrder::Acquire => matches!(
            success,
            MemoryOrder::Acquire | MemoryOrder::AcqRel | MemoryOrder::SeqCst
        ),
        MemoryOrder::SeqCst => matches!(success, MemoryOrder::SeqCst),
    }
}
