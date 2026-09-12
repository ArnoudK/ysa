use inkwell::{AddressSpace, values::PointerValue};
use ysa_mir::{MirFunction, MirModule, Operand, Rvalue, Statement, Terminator};
use ysa_sema::{AllocatorKind, Type};

use super::mir_struct_shape;

pub(super) fn gc_address_space(gc_managed: bool) -> AddressSpace {
    if gc_managed {
        AddressSpace::from(1u16)
    } else {
        AddressSpace::default()
    }
}

pub(super) fn points_into_gc_heap(ptr: PointerValue<'_>) -> bool {
    ptr.get_type().get_address_space() == AddressSpace::from(1u16)
}

pub(super) fn allocator_tag(kind: AllocatorKind) -> u64 {
    match kind {
        AllocatorKind::C => 0,
        AllocatorKind::Arena => 1,
        AllocatorKind::Gc => 2,
        AllocatorKind::Stack => 3,
    }
}

pub(super) fn module_uses_gc(mir: &MirModule) -> bool {
    mir.functions.iter().any(function_uses_gc)
}

pub(super) fn function_uses_gc(function: &MirFunction) -> bool {
    function.gc_enabled
        || function.return_type.uses_gc_managed_refs()
        || function
            .locals
            .iter()
            .any(|local| local.ty.uses_gc_managed_refs())
        || function.blocks.iter().any(|block| {
            block.statements.iter().any(statement_uses_gc) || terminator_uses_gc(&block.terminator)
        })
}

fn statement_uses_gc(statement: &Statement) -> bool {
    match statement {
        Statement::Assign {
            target: _, value, ..
        }
        | Statement::Eval { value, .. } => rvalue_uses_gc(value),
        Statement::Asm { .. } => false,
    }
}

fn terminator_uses_gc(terminator: &Terminator) -> bool {
    match terminator {
        Terminator::Return { value, .. } => value.as_ref().is_some_and(operand_uses_gc),
        Terminator::Unreachable { .. } | Terminator::Goto { .. } => false,
        Terminator::Switch { discr, .. } => operand_uses_gc(discr),
    }
}

fn rvalue_uses_gc(value: &Rvalue) -> bool {
    match value {
        Rvalue::Assert { .. } => false,
        Rvalue::Use { ty, operand, .. } => ty.uses_gc_managed_refs() || operand_uses_gc(operand),
        Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => atomic_rvalue_uses_gc(value),
        // Volatile accesses are rejected on garbage-collected storage by MIR
        // validation, so they never introduce GC-managed references.
        Rvalue::VolatileLoad { ty, pointer, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(pointer)
        }
        Rvalue::VolatileStore {
            ty, pointer, value, ..
        } => ty.uses_gc_managed_refs() || operand_uses_gc(pointer) || operand_uses_gc(value),
        Rvalue::Binary { ty, lhs, rhs, .. } | Rvalue::Compare { ty, lhs, rhs, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(lhs) || operand_uses_gc(rhs)
        }
        Rvalue::AggregateStruct { ty, fields, .. } => {
            ty.uses_gc_managed_refs() || fields.iter().any(operand_uses_gc)
        }
        Rvalue::Variant { ty, payload, .. } => {
            ty.uses_gc_managed_refs() || payload.as_ref().is_some_and(operand_uses_gc)
        }
        Rvalue::AddressOf { ty, .. } => ty.uses_gc_managed_refs(),
        Rvalue::Cast { ty, value, .. } => ty.uses_gc_managed_refs() || operand_uses_gc(value),
        Rvalue::Not { operand, .. } => operand_uses_gc(operand),
        Rvalue::GcEnable { .. }
        | Rvalue::InitGc { .. }
        | Rvalue::GcSpawn { .. }
        | Rvalue::GcJoin { .. } => true,
        Rvalue::GcAllocator { gc, .. } | Rvalue::Collect { gc, .. } => operand_uses_gc(gc),
        Rvalue::Alloc {
            allocator_value,
            ty,
            element_ty,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(allocator_value)
                || element_ty.uses_gc_managed_refs()
                || operand_uses_gc(count)
        }
        Rvalue::Realloc {
            allocator_value,
            ty,
            value,
            count,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(allocator_value)
                || operand_uses_gc(value)
                || operand_uses_gc(count)
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => operand_uses_gc(allocator_value) || operand_uses_gc(value),
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            operand_uses_gc(dst)
                || operand_uses_gc(src)
                || count.as_ref().is_some_and(operand_uses_gc)
        }
        Rvalue::MemSet { dst, value, .. } => operand_uses_gc(dst) || operand_uses_gc(value),
        Rvalue::Call { ty, args, .. } => {
            ty.uses_gc_managed_refs() || args.iter().any(operand_uses_gc)
        }
        Rvalue::CallPtr {
            ty, callee, args, ..
        } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(callee) || args.iter().any(operand_uses_gc)
        }
        Rvalue::Closure {
            ty, environment, ..
        } => ty.uses_gc_managed_refs() || operand_uses_gc(environment),
        Rvalue::ProtocolObject { object, .. } => operand_uses_gc(object),
        Rvalue::ProtocolCall {
            ty, object, args, ..
        } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(object) || args.iter().any(operand_uses_gc)
        }
        Rvalue::SliceIndex { .. } | Rvalue::SliceRange { .. } => slice_rvalue_uses_gc(value),
    }
}

fn slice_rvalue_uses_gc(value: &Rvalue) -> bool {
    match value {
        Rvalue::SliceIndex {
            element_ty,
            slice,
            index,
            ..
        } => element_ty.uses_gc_managed_refs() || operand_uses_gc(slice) || operand_uses_gc(index),
        Rvalue::SliceRange {
            ty,
            slice,
            start,
            end,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(slice)
                || operand_uses_gc(start)
                || end.as_ref().is_some_and(operand_uses_gc)
        }
        _ => false,
    }
}

fn atomic_rvalue_uses_gc(value: &Rvalue) -> bool {
    match value {
        Rvalue::AtomicInit { ty, value, .. } => ty.uses_gc_managed_refs() || operand_uses_gc(value),
        Rvalue::AtomicLoad { ty, pointer, .. } => {
            ty.uses_gc_managed_refs() || operand_uses_gc(pointer)
        }
        Rvalue::AtomicStore {
            ty, pointer, value, ..
        }
        | Rvalue::AtomicRmw {
            ty, pointer, value, ..
        } => ty.uses_gc_managed_refs() || operand_uses_gc(pointer) || operand_uses_gc(value),
        Rvalue::AtomicCompareExchange {
            ty,
            pointer,
            expected,
            desired,
            ..
        } => {
            ty.uses_gc_managed_refs()
                || operand_uses_gc(pointer)
                || operand_uses_gc(expected)
                || operand_uses_gc(desired)
        }
        _ => false,
    }
}

fn operand_uses_gc(operand: &Operand) -> bool {
    match operand {
        Operand::Const(_) | Operand::Copy(_) => false,
    }
}

pub(super) fn type_contains_gc_trace_edges(ty: &Type, mir: &MirModule) -> bool {
    match ty {
        Type::Pointer {
            gc_managed: true, ..
        }
        | Type::Slice {
            gc_managed: true, ..
        }
        | Type::UnknownArray {
            gc_managed: true, ..
        } => true,
        Type::FixedArray { element, .. } => type_contains_gc_trace_edges(element, mir),
        Type::Pointer {
            gc_managed: false, ..
        }
        | Type::Slice {
            gc_managed: false, ..
        }
        | Type::UnknownArray {
            gc_managed: false, ..
        }
        | Type::Gc
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::ISize
        | Type::Flags { .. }
        | Type::F32
        | Type::F64
        | Type::String
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Type
        | Type::Allocator
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
        | Type::Proc { .. }
        | Type::DynamicProtocol(_)
        | Type::Module(_)
        | Type::Unknown => false,
        Type::Atomic(inner) | Type::Option(inner) => type_contains_gc_trace_edges(inner, mir),
        Type::ErrorUnion { error, payload } => {
            type_contains_gc_trace_edges(error, mir) || type_contains_gc_trace_edges(payload, mir)
        }
        Type::Aggregate(aggregate) => {
            // Unions hold scalar plain data only and lower to one integer
            // storage slot; they never contain traced edges.
            if mir_struct_shape(mir, aggregate)
                .is_some_and(|shape| shape.kind == ysa_mir::MirAggregateKind::Union)
            {
                return false;
            }
            mir_struct_shape(mir, aggregate).is_some_and(|shape| {
                shape
                    .field_types
                    .iter()
                    .any(|field_ty| type_contains_gc_trace_edges(field_ty, mir))
            })
        }
    }
}

pub(super) fn gc_trace_key(ty: &Type) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in trace_type_identity(ty).as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn trace_type_identity(ty: &Type) -> String {
    match ty {
        Type::Pointer {
            pointee,
            mutable,
            gc_managed,
            allocator,
        } => format!(
            "ptr(mut={mutable},gc={gc_managed},alloc={allocator:?},to={})",
            trace_type_identity(pointee)
        ),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => format!(
            "slice(mut={mutable},gc={gc_managed},alloc={allocator:?},elem={})",
            trace_type_identity(element)
        ),
        Type::UnknownArray {
            element,
            zero_terminated,
            gc_managed,
            allocator,
            mutable,
        } => format!(
            "unknown_array(zero={zero_terminated},mut={mutable},gc={gc_managed},alloc={allocator:?},elem={})",
            trace_type_identity(element)
        ),
        Type::FixedArray { element, len } => {
            format!("array(len={len},elem={})", trace_type_identity(element))
        }
        Type::Option(inner) => format!("option({})", trace_type_identity(inner)),
        Type::ErrorUnion { error, payload } => format!(
            "error_union(err={},ok={})",
            trace_type_identity(error),
            trace_type_identity(payload)
        ),
        Type::Aggregate(aggregate) => format!(
            "aggregate({:?},{}:{})",
            aggregate.module_key, aggregate.decl_id.0, aggregate.name
        ),
        _ => format!("{ty:?}"),
    }
}
