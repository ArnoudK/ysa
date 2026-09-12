//! Determines whether a MIR module needs the native allocation runtime.

use ysa_mir::{Constant, MirModule, Operand, Rvalue, Statement, Terminator};
use ysa_sema::{AllocatorKind, Type};

pub(crate) fn module_uses_alloc_runtime(module: &MirModule) -> bool {
    module.functions.iter().any(|function| {
        function.gc_enabled
            || function.return_type.uses_gc_managed_refs()
            || function
                .locals
                .iter()
                .any(|local| local.ty.uses_gc_managed_refs())
            || function
                .blocks
                .iter()
                .any(|block| terminator_uses_alloc_runtime(&block.terminator))
            || function.blocks.iter().any(|block| {
                block.statements.iter().any(|statement| match statement {
                    Statement::Assign { value, .. } | Statement::Eval { value, .. } => {
                        rvalue_uses_alloc_runtime(value)
                    }
                    Statement::Asm { .. } => false,
                })
            })
    })
}

pub(crate) fn module_uses_gc_runtime(module: &MirModule) -> bool {
    module.functions.iter().any(|function| {
        function.gc_enabled
            || function.return_type.uses_gc_managed_refs()
            || function
                .locals
                .iter()
                .any(|local| local.ty.uses_gc_managed_refs())
            || function.blocks.iter().any(|block| {
                block.statements.iter().any(|statement| {
                    let value = match statement {
                        Statement::Assign { value, .. } | Statement::Eval { value, .. } => value,
                        Statement::Asm { .. } => return false,
                    };
                    value.result_type().uses_gc_managed_refs()
                        || matches!(
                            value,
                            Rvalue::GcEnable { .. }
                                | Rvalue::InitGc { .. }
                                | Rvalue::GcAllocator { .. }
                                | Rvalue::GcSpawn { .. }
                                | Rvalue::GcJoin { .. }
                                | Rvalue::Collect { .. }
                        )
                })
            })
    })
}

fn terminator_uses_alloc_runtime(terminator: &Terminator) -> bool {
    match terminator {
        Terminator::Return { value, .. } => value.as_ref().is_some_and(operand_uses_alloc_runtime),
        Terminator::Unreachable { .. } | Terminator::Goto { .. } => false,
        Terminator::Switch { discr, .. } => operand_uses_alloc_runtime(discr),
    }
}

fn volatile_rvalue_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::VolatileLoad { ty, pointer, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(pointer)
        }
        Rvalue::VolatileStore {
            ty, pointer, value, ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(pointer)
                || operand_uses_alloc_runtime(value)
        }
        _ => false,
    }
}

fn rvalue_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::Assert { .. } => false,
        Rvalue::Use { ty, operand, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(operand)
        }
        Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => atomic_rvalue_uses_alloc_runtime(value),
        // Volatile accesses never touch garbage-collected storage.
        Rvalue::VolatileLoad { .. } | Rvalue::VolatileStore { .. } => {
            volatile_rvalue_uses_alloc_runtime(value)
        }
        Rvalue::Binary { ty, lhs, rhs, .. } | Rvalue::Compare { ty, lhs, rhs, .. } => {
            typed_operands_use_alloc_runtime(ty, [lhs, rhs])
        }
        Rvalue::AggregateStruct { ty, fields, .. } => typed_operands_use_alloc_runtime(ty, fields),
        Rvalue::Variant { ty, payload, .. } => {
            ty.uses_gc_managed_refs() || payload.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::AddressOf { ty, .. } => ty.uses_gc_managed_refs(),
        Rvalue::Cast { ty, value, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(value)
        }
        Rvalue::Not { operand, .. } => operand_uses_alloc_runtime(operand),
        Rvalue::GcEnable { .. }
        | Rvalue::InitGc { .. }
        | Rvalue::GcSpawn { .. }
        | Rvalue::GcJoin { .. }
        | Rvalue::Realloc { .. } => true,
        Rvalue::GcAllocator { gc, .. } | Rvalue::Collect { gc, .. } => {
            operand_uses_alloc_runtime(gc)
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => typed_operands_use_alloc_runtime(&Type::Unit, [allocator_value, value]),
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            typed_operands_use_alloc_runtime(&Type::Unit, [dst, src])
                || count.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::MemSet { dst, value, .. } => {
            typed_operands_use_alloc_runtime(&Type::Unit, [dst, value])
        }
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            typed_operands_use_alloc_runtime(ty, [slice, start])
                || end.as_ref().is_some_and(operand_uses_alloc_runtime)
        }
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || alloc_value_uses_alloc_runtime(allocator_value)
                || element_ty.uses_gc_managed_refs()
                || operand_uses_alloc_runtime(count)
        }
        Rvalue::Call { .. } | Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. } => {
            call_uses_alloc_runtime(value)
        }
        Rvalue::Closure {
            ty,
            environment: object,
            ..
        }
        | Rvalue::ProtocolObject { ty, object, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_alloc_runtime(object)
        }
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => typed_operands_use_alloc_runtime(element_ty, [slice, index]),
    }
}

fn typed_operands_use_alloc_runtime<'a>(
    ty: &Type,
    operands: impl IntoIterator<Item = &'a Operand>,
) -> bool {
    ty.uses_gc_managed_refs() || operands.into_iter().any(operand_uses_alloc_runtime)
}

fn atomic_rvalue_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::AtomicInit { ty, value, .. } => typed_operands_use_alloc_runtime(ty, [value]),
        Rvalue::AtomicLoad { ty, pointer, .. } => typed_operands_use_alloc_runtime(ty, [pointer]),
        Rvalue::AtomicStore {
            ty, pointer, value, ..
        }
        | Rvalue::AtomicRmw {
            ty, pointer, value, ..
        } => typed_operands_use_alloc_runtime(ty, [pointer, value]),
        Rvalue::AtomicCompareExchange {
            ty,
            pointer,
            expected,
            desired,
            ..
        } => typed_operands_use_alloc_runtime(ty, [pointer, expected, desired]),
        _ => false,
    }
}

fn operand_uses_alloc_runtime(_operand: &Operand) -> bool {
    false
}

fn alloc_value_uses_alloc_runtime(operand: &Operand) -> bool {
    match operand {
        Operand::Const(Constant::Allocator(kind)) => {
            matches!(kind, AllocatorKind::Arena | AllocatorKind::Gc)
        }
        Operand::Const(_) => false,
        Operand::Copy(_) => true,
    }
}

fn call_uses_alloc_runtime(value: &Rvalue) -> bool {
    match value {
        Rvalue::Call {
            ty, args, callee, ..
        } => {
            matches!(callee, ysa_mir::CallTarget::Extern(symbol) if symbol.starts_with("ysa_windows_"))
                || typed_operands_use_alloc_runtime(ty, args.iter())
        }
        Rvalue::CallPtr {
            ty,
            callee: receiver,
            args,
            ..
        }
        | Rvalue::ProtocolCall {
            ty,
            object: receiver,
            args,
            ..
        } => {
            typed_operands_use_alloc_runtime(ty, args.iter())
                || operand_uses_alloc_runtime(receiver)
        }
        _ => false,
    }
}
