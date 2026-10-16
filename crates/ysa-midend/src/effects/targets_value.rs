//! Finite callable target sets and sparse fields for by-value propagation.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Target {
    pub function: u32,
    pub bound_receiver: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct TargetSet {
    pub functions: BTreeSet<Target>,
    pub unknown: bool,
}

impl TargetSet {
    pub fn merge(&mut self, other: &Self) -> bool {
        let previous = self.functions.len();
        self.functions.extend(&other.functions);
        let changed = previous != self.functions.len() || (other.unknown && !self.unknown);
        self.unknown |= other.unknown;
        changed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Field {
    Value(usize),
    Method(usize),
    /// All fixed-array elements share a target set, independent of array size.
    Element,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Value {
    pub targets: TargetSet,
    pub fields: BTreeMap<Field, Self>,
}

impl Value {
    pub fn unknown() -> Self {
        Self {
            targets: TargetSet {
                unknown: true,
                ..TargetSet::default()
            },
            fields: BTreeMap::new(),
        }
    }

    pub fn function(function: u32, bound_receiver: bool) -> Self {
        Self {
            targets: TargetSet {
                functions: BTreeSet::from([Target {
                    function,
                    bound_receiver,
                }]),
                unknown: false,
            },
            fields: BTreeMap::new(),
        }
    }

    pub fn merge(&mut self, other: &Self) -> bool {
        let mut changed = self.targets.merge(&other.targets);
        for (field, value) in &other.fields {
            changed |= self.fields.entry(*field).or_default().merge(value);
        }
        changed
    }

    pub fn field(&self, field: Field) -> Self {
        let mut value = self.fields.get(&field).cloned().unwrap_or_default();
        value.targets.unknown |= self.targets.unknown;
        value
    }

    pub fn expose(&self, targets: &mut BTreeSet<Target>) {
        targets.extend(&self.targets.functions);
        for value in self.fields.values() {
            value.expose(targets);
        }
    }
}
