//! Benchmark prototype: strict identity is separate from semantic type compatibility.

use std::hash::{Hash, Hasher};
use ysa_sema::{AggregateType, CanonicalPath, DeclId, ModuleKey, Type};

pub fn verify_identity() {
    let module = ModuleKey::SourcePath("source.ysa".into());
    let other_module = ModuleKey::SourcePath("other.ysa".into());
    let resolved = |module_key| AggregateType {
        decl_id: DeclId(1),
        module_key: Some(module_key),
        generated_identity: None,
        name: "Item".into(),
    };
    let unresolved = AggregateType::unresolved("Item");
    let first = resolved(module.clone());
    let second = resolved(other_module.clone());
    // Semantic compatibility equality cannot be used for hash keys.
    assert!(unresolved == first && unresolved == second && first != second);
    assert!(!equal_aggregate(&unresolved, &first));
    assert!(!equal_aggregate(&unresolved, &second));
    assert!(!equal_aggregate(&first, &second));

    let identity = CanonicalPath::new(module)
        .child("Factory")
        .with_instantiation("i32");
    let mut generated = first;
    generated.generated_identity = Some(identity.clone());
    let mut republished = second;
    republished.generated_identity = Some(identity.clone());
    assert!(equal_aggregate(&generated, &republished));
    republished.generated_identity = Some(identity.child("Nested"));
    assert!(!equal_aggregate(&generated, &republished));

    let keys: std::collections::HashSet<_> = [
        StructuralTypeKey(Type::Aggregate(generated.clone())),
        StructuralTypeKey(Type::Aggregate(republished)),
        StructuralTypeKey(Type::DynamicProtocol(generated)),
    ]
    .into_iter()
    .collect();
    assert_eq!(keys.len(), 3);
}

#[derive(Clone)]
pub struct StructuralTypeKey(pub Type);

impl Hash for StructuralTypeKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        hash_type(&self.0, state);
    }
}

fn hash_aggregate<H: Hasher>(ty: &AggregateType, state: &mut H) {
    if let Some(identity) = &ty.generated_identity {
        0u8.hash(state);
        identity.hash(state);
    } else if ty.is_resolved() {
        1u8.hash(state);
        ty.module_key.hash(state);
        ty.decl_id.hash(state);
    } else {
        2u8.hash(state);
        ty.name.hash(state);
    }
}

fn hash_type<H: Hasher>(ty: &Type, state: &mut H) {
    std::mem::discriminant(ty).hash(state);
    match ty {
        Type::Slice {
            element,
            mutable,
            zero_terminated,
        }
        | Type::UnknownArray {
            element,
            mutable,
            zero_terminated,
        } => {
            mutable.hash(state);
            zero_terminated.hash(state);
            hash_type(element, state);
        }
        Type::FixedArray { element, len } => {
            len.hash(state);
            hash_type(element, state);
        }
        Type::Pointer { pointee, mutable } => {
            mutable.hash(state);
            hash_type(pointee, state);
        }
        Type::Option(inner) | Type::Atomic(inner) => hash_type(inner, state),
        Type::ErrorUnion { error, payload } => {
            hash_type(error, state);
            hash_type(payload, state);
        }
        Type::Proc {
            params,
            return_type,
        } => {
            params.len().hash(state);
            for param in params.iter() {
                param.name.hash(state);
                hash_type(&param.ty, state);
            }
            hash_type(return_type, state);
        }
        Type::Aggregate(aggregate) | Type::DynamicProtocol(aggregate) => {
            hash_aggregate(aggregate, state);
        }
        Type::Flags { aggregate, repr } => {
            hash_aggregate(aggregate, state);
            std::mem::discriminant(repr).hash(state);
        }
        Type::Module(path) => path.hash(state),
        Type::Type
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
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
        | Type::F32
        | Type::F64
        | Type::String
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unit
        | Type::Unknown => {}
    }
}

fn equal_aggregate(left: &AggregateType, right: &AggregateType) -> bool {
    match (&left.generated_identity, &right.generated_identity) {
        (Some(left), Some(right)) => left == right,
        (None, None) if left.is_resolved() && right.is_resolved() => {
            left.module_key == right.module_key && left.decl_id == right.decl_id
        }
        (None, None) if !left.is_resolved() && !right.is_resolved() => left.name == right.name,
        _ => false,
    }
}

impl PartialEq for StructuralTypeKey {
    fn eq(&self, other: &Self) -> bool {
        equal_type(&self.0, &other.0)
    }
}

impl Eq for StructuralTypeKey {}

fn equal_type(left: &Type, right: &Type) -> bool {
    if std::mem::discriminant(left) != std::mem::discriminant(right) {
        return false;
    }
    match (left, right) {
        (
            Type::Slice {
                element: le,
                mutable: lm,
                zero_terminated: lz,
            },
            Type::Slice {
                element: re,
                mutable: rm,
                zero_terminated: rz,
            },
        )
        | (
            Type::UnknownArray {
                element: le,
                mutable: lm,
                zero_terminated: lz,
            },
            Type::UnknownArray {
                element: re,
                mutable: rm,
                zero_terminated: rz,
            },
        ) => lm == rm && lz == rz && equal_type(le, re),
        (
            Type::FixedArray {
                element: le,
                len: ll,
            },
            Type::FixedArray {
                element: re,
                len: rl,
            },
        ) => ll == rl && equal_type(le, re),
        (
            Type::Pointer {
                pointee: lp,
                mutable: lm,
            },
            Type::Pointer {
                pointee: rp,
                mutable: rm,
            },
        ) => lm == rm && equal_type(lp, rp),
        (Type::Option(left), Type::Option(right)) | (Type::Atomic(left), Type::Atomic(right)) => {
            equal_type(left, right)
        }
        (
            Type::ErrorUnion {
                error: le,
                payload: lp,
            },
            Type::ErrorUnion {
                error: re,
                payload: rp,
            },
        ) => equal_type(le, re) && equal_type(lp, rp),
        (
            Type::Proc {
                params: lp,
                return_type: lr,
            },
            Type::Proc {
                params: rp,
                return_type: rr,
            },
        ) => {
            lp.len() == rp.len()
                && lp
                    .iter()
                    .zip(rp.iter())
                    .all(|(left, right)| left.name == right.name && equal_type(&left.ty, &right.ty))
                && equal_type(lr, rr)
        }
        (Type::Aggregate(left), Type::Aggregate(right))
        | (Type::DynamicProtocol(left), Type::DynamicProtocol(right)) => {
            equal_aggregate(left, right)
        }
        (
            Type::Flags {
                aggregate: la,
                repr: lr,
            },
            Type::Flags {
                aggregate: ra,
                repr: rr,
            },
        ) => lr == rr && equal_aggregate(la, ra),
        (Type::Module(left), Type::Module(right)) => left == right,
        _ => true,
    }
}
