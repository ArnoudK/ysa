use ysa_mir::MirModule;
use ysa_sema::Type;

use super::mir_struct_shape;

pub(super) fn type_contains_gc_trace_edges(ty: &Type, mir: &MirModule) -> bool {
    match ty {
        Type::Pointer { .. }
        | Type::Slice { .. }
        | Type::UnknownArray { .. }
        | Type::String
        | Type::Proc { .. }
        | Type::DynamicProtocol(_) => true,
        Type::FixedArray { element, .. } => type_contains_gc_trace_edges(element, mir),
        Type::Bool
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
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Type
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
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

pub(super) fn reference_pair_pointer_index(ty: &Type) -> Option<u32> {
    match ty {
        Type::DynamicProtocol(_) => Some(0),
        Type::Slice { .. } | Type::String | Type::Proc { .. } => Some(1),
        _ => None,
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
        Type::Pointer { pointee, mutable } => {
            format!("ptr(mut={mutable},to={})", trace_type_identity(pointee))
        }
        Type::Slice {
            element,
            zero_terminated: _,
            mutable,
        } => format!("slice(mut={mutable},elem={})", trace_type_identity(element)),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => format!(
            "unknown_array(zero={zero_terminated},mut={mutable},elem={})",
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
