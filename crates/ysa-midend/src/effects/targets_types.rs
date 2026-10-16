//! Callable-bearing inline types and unknown parameter inputs.

use std::collections::HashSet;
use ysa_mir::MirModule;
use ysa_sema::{AggregateKey, Type};

use super::targets_value::{Field, Value};

pub(super) fn contains_callable(ty: &Type, module: &MirModule) -> bool {
    if !matches!(
        ty,
        Type::Proc { .. }
            | Type::DynamicProtocol(_)
            | Type::Aggregate(_)
            | Type::FixedArray { .. }
            | Type::Option(_)
            | Type::Atomic(_)
            | Type::ErrorUnion { .. }
    ) {
        return false;
    }
    let mut stack = vec![ty];
    let mut visited = HashSet::<&AggregateKey>::new();
    while let Some(ty) = stack.pop() {
        match ty {
            Type::Proc { .. } | Type::DynamicProtocol(_) => return true,
            Type::Aggregate(aggregate)
                if module
                    .structs
                    .key_for_aggregate(aggregate)
                    .is_some_and(|key| visited.insert(key)) =>
            {
                if let Some(shape) = module.structs.get_aggregate(aggregate) {
                    stack.extend(&shape.field_types);
                }
            }
            Type::FixedArray { element, .. } | Type::Option(element) | Type::Atomic(element) => {
                stack.push(element);
            }
            Type::ErrorUnion { error, payload } => {
                stack.push(error);
                stack.push(payload);
            }
            _ => {}
        }
    }
    false
}

pub(super) fn seed_unknown_inputs(value: &mut Value, ty: &Type, module: &MirModule) {
    seed_unknown_fields(value, ty, module, &mut HashSet::new());
}

fn seed_unknown_fields(
    value: &mut Value,
    ty: &Type,
    module: &MirModule,
    path: &mut HashSet<AggregateKey>,
) {
    if value.targets.unknown {
        return;
    }
    match ty {
        Type::Proc { .. } if value.targets.functions.is_empty() => {
            value.targets.unknown = true;
        }
        Type::DynamicProtocol(_) if value.fields.is_empty() => {
            value.targets.unknown = true;
        }
        Type::Aggregate(aggregate) => {
            let Some(key) = module.structs.key_for_aggregate(aggregate) else {
                value.targets.unknown = true;
                return;
            };
            if !path.insert(key.clone()) {
                value.targets.unknown = true;
                return;
            }
            if let Some(shape) = module.structs.get_aggregate(aggregate) {
                for (index, ty) in shape.field_types.iter().enumerate() {
                    if contains_callable(ty, module) {
                        seed_unknown_fields(
                            value.fields.entry(Field::Value(index)).or_default(),
                            ty,
                            module,
                            path,
                        );
                    }
                }
            }
            path.remove(key);
        }
        Type::FixedArray { element, .. } => {
            seed_unknown_fields(
                value.fields.entry(Field::Element).or_default(),
                element,
                module,
                path,
            );
        }
        Type::Option(_) | Type::Atomic(_) | Type::ErrorUnion { .. } => {
            value.targets.unknown = true;
        }
        _ => {}
    }
}
