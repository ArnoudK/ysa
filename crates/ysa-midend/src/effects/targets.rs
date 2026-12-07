//! Closed-program, flow-insensitive targets for callables passed by value.
//!
//! Assignments merge rather than overwrite, so branch and loop order cannot hide
//! a target. References and unsupported storage stay unknown. Address-taking
//! invalidates local knowledge because this analysis does not model aliases.

use std::collections::BTreeSet;

use ysa_mir::{
    CallTarget, Constant, MirModule, Operand, Place, Projection, Rvalue, Statement, Terminator,
};
use ysa_sema::Type;

use super::collect::reachable_blocks;
use super::targets_types::{contains_callable, seed_unknown_inputs};
use super::targets_value::{Field, Target, TargetSet, Value};

struct FunctionValues {
    tracked: Vec<bool>,
    locals: Vec<Value>,
    inputs: Vec<Value>,
    returns: Value,
    tracked_return: bool,
    reachable: Vec<bool>,
}

pub(super) struct Targets<'a> {
    module: &'a MirModule,
    functions: Vec<FunctionValues>,
}

impl<'a> Targets<'a> {
    pub fn analyze(module: &'a MirModule) -> Self {
        if !needs_targets(module) {
            return Self {
                module,
                functions: Vec::new(),
            };
        }
        let functions = module
            .functions
            .iter()
            .map(|function| {
                let tracked: Vec<_> = function
                    .locals
                    .iter()
                    .map(|local| contains_callable(&local.ty, module))
                    .collect();
                let mut locals = vec![Value::default(); function.locals.len()];
                if function.export.is_some() {
                    for (index, local) in locals.iter_mut().take(function.param_count).enumerate() {
                        if tracked[index] {
                            *local = Value::unknown();
                        }
                    }
                }
                FunctionValues {
                    tracked,
                    locals,
                    inputs: vec![Value::default(); function.param_count],
                    returns: Value::default(),
                    tracked_return: contains_callable(&function.return_type, module),
                    reachable: reachable_blocks(function),
                }
            })
            .collect();
        let mut analysis = Self { module, functions };
        while analysis.propagate() {}
        // A parameter without a closed-program input is an unknown boundary,
        // not an empty set. Keep inputs separate from assignments to parameters.
        for (index, function) in module.functions.iter().enumerate() {
            for (param, local) in function
                .locals
                .iter()
                .take(function.param_count)
                .enumerate()
            {
                if analysis.functions[index].tracked[param] {
                    let mut input = analysis.functions[index].inputs[param].clone();
                    seed_unknown_inputs(&mut input, &local.ty, module);
                    analysis.functions[index].locals[param].merge(&input);
                }
            }
        }
        while analysis.propagate() {}
        analysis
    }

    pub fn procedure_targets(&self, function: usize, operand: &Operand) -> TargetSet {
        self.operand(function, operand).targets
    }

    pub fn call_targets(&self, function: usize, value: &Rvalue) -> TargetSet {
        match value {
            Rvalue::Call {
                callee: CallTarget::Function(target),
                ..
            } => Value::function(target.0, false).targets,
            Rvalue::Call {
                callee: CallTarget::Extern { .. },
                ..
            } => TargetSet {
                unknown: true,
                ..TargetSet::default()
            },
            Rvalue::CallPtr { callee, .. } => self.operand(function, callee).targets,
            Rvalue::ProtocolCall {
                object,
                method_index,
                ..
            } => {
                self.operand(function, object)
                    .field(Field::Method(*method_index as usize))
                    .targets
            }
            _ => TargetSet::default(),
        }
    }

    fn propagate(&mut self) -> bool {
        let mut changed = false;
        for (index, function) in self.module.functions.iter().enumerate() {
            for (block_index, block) in function.blocks.iter().enumerate() {
                if !self.functions[index].reachable[block_index] {
                    continue;
                }
                for statement in &block.statements {
                    let value = match statement {
                        Statement::Assign { target, value, .. } => {
                            if self.functions[index].tracked[target.local.0 as usize] {
                                let result = self.rvalue(index, value);
                                changed |= self.assign(index, target, &result);
                            }
                            value
                        }
                        Statement::Eval { value, .. } => value,
                        Statement::Asm { operands, .. } => {
                            for operand in operands {
                                if operand.direction != ysa_mir::MirAsmDirection::In
                                    && let Some(place) = &operand.place
                                {
                                    changed |= self.invalidate(index, place);
                                }
                                if operand.direction != ysa_mir::MirAsmDirection::Out {
                                    changed |= self.expose(&self.operand(index, &operand.value));
                                }
                            }
                            continue;
                        }
                    };
                    if let Rvalue::AddressOf { place, .. } = value {
                        changed |= self.invalidate(index, place);
                    }
                    changed |= self.propagate_call(index, value);
                    // These representations do not preserve a tracked field path. Their
                    // callable payloads escape, so their parameters must stay unknown.
                    if let Rvalue::Variant {
                        payload: Some(operand),
                        ..
                    }
                    | Rvalue::Cast { value: operand, .. }
                    | Rvalue::AtomicInit { value: operand, .. } = value
                    {
                        changed |= self.expose(&self.operand(index, operand));
                    }
                    if let Statement::Assign { target, .. } = statement
                        && self.value_path(index, target).is_none()
                    {
                        changed |= self.expose(&self.rvalue(index, value));
                    }
                }
                if let Terminator::Return {
                    value: Some(operand),
                    ..
                } = &block.terminator
                    && self.functions[index].tracked_return
                {
                    let value = self.operand(index, operand);
                    changed |= self.functions[index].returns.merge(&value);
                    if function.export.is_some() {
                        changed |= self.expose(&value);
                    }
                }
            }
        }
        changed
    }

    fn propagate_call(&mut self, index: usize, value: &Rvalue) -> bool {
        let args = match value {
            Rvalue::Call { args, .. }
            | Rvalue::CallPtr { args, .. }
            | Rvalue::ProtocolCall { args, .. } => args,
            Rvalue::GcSpawn { function, .. } => {
                return self.expose(&Value::function(function.0, false));
            }
            _ => return false,
        };
        let targets = self.call_targets(index, value);
        let mut changed = false;
        if targets.unknown {
            for arg in args.iter() {
                changed |= self.expose(&self.operand(index, arg));
            }
        }
        for target in &targets.functions {
            let callee = target.function as usize;
            let prefix = usize::from(target.bound_receiver);
            for (arg_index, arg) in args.iter().enumerate() {
                let param = arg_index + prefix;
                if self.functions[callee].tracked[param] {
                    let value = self.operand(index, arg);
                    changed |= self.functions[callee].inputs[param].merge(&value);
                    changed |= self.functions[callee].locals[param].merge(&value);
                }
            }
        }
        changed
    }

    fn rvalue(&self, function: usize, value: &Rvalue) -> Value {
        match value {
            Rvalue::Use { operand, .. } => self.operand(function, operand),
            Rvalue::Closure {
                function: target, ..
            } => Value::function(target.0, true),
            Rvalue::ProtocolObject { methods, .. } => Value {
                fields: methods
                    .iter()
                    .enumerate()
                    .map(|(index, target)| (Field::Method(index), Value::function(target.0, true)))
                    .collect(),
                ..Value::default()
            },
            Rvalue::AggregateStruct {
                ty: Type::FixedArray { .. },
                fields,
                ..
            } => {
                let mut element = Value::default();
                for operand in fields {
                    element.merge(&self.operand(function, operand));
                }
                Value {
                    fields: [(Field::Element, element)].into(),
                    ..Value::default()
                }
            }
            Rvalue::ArraySplat { value, .. } => Value {
                fields: [(Field::Element, self.operand(function, value))].into(),
                ..Value::default()
            },
            Rvalue::SliceIndex { slice, .. } => {
                if self
                    .module
                    .operand_type(&self.module.functions[function], slice)
                    .is_ok_and(|ty| matches!(ty, Type::FixedArray { .. }))
                {
                    self.operand(function, slice).field(Field::Element)
                } else {
                    Value::unknown()
                }
            }
            Rvalue::AggregateStruct { fields, .. } => Value {
                fields: fields
                    .iter()
                    .enumerate()
                    .map(|(index, operand)| (Field::Value(index), self.operand(function, operand)))
                    .collect(),
                ..Value::default()
            },
            Rvalue::Call { .. } | Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. } => {
                let targets = self.call_targets(function, value);
                let mut result = if targets.unknown {
                    Value::unknown()
                } else {
                    Value::default()
                };
                for target in targets.functions {
                    result.merge(&self.functions[target.function as usize].returns);
                }
                result
            }
            _ => Value::unknown(),
        }
    }

    fn operand(&self, function: usize, operand: &Operand) -> Value {
        match operand {
            Operand::Const(Constant::ProcRef { function, .. }) => {
                Value::function(function.0, false)
            }
            Operand::Copy(place) => {
                let Some(path) = self.value_path(function, place) else {
                    return Value::unknown();
                };
                if !self.functions[function].tracked[place.local.0 as usize] {
                    return Value::default();
                }
                let mut value = self.functions[function].locals[place.local.0 as usize].clone();
                for field in path {
                    value = value.field(field);
                }
                value
            }
            Operand::Const(_) => Value::default(),
        }
    }

    fn assign(&mut self, function: usize, place: &Place, value: &Value) -> bool {
        let Some(path) = self.value_path(function, place) else {
            return false;
        };
        let local = &mut self.functions[function].locals[place.local.0 as usize];
        let mut destination = local;
        for field in path {
            destination = destination.fields.entry(field).or_default();
        }
        destination.merge(value)
    }

    /// Only inline fields and fixed arrays have locally tracked storage.
    fn value_path(&self, function: usize, place: &Place) -> Option<Vec<Field>> {
        if place
            .projections
            .iter()
            .any(|projection| matches!(projection, Projection::Deref))
        {
            return None;
        }
        let root = &self.module.functions[function].locals[place.local.0 as usize].ty;
        let mut path = Vec::with_capacity(place.projections.len());
        for (index, projection) in place.projections.iter().enumerate() {
            match projection {
                Projection::Field(index) => path.push(Field::Value(*index as usize)),
                Projection::Index(_) => {
                    let base = self
                        .module
                        .project_place_type(root, &place.projections[..index])
                        .ok()?;
                    if !matches!(base, Type::FixedArray { .. }) {
                        return None;
                    }
                    path.push(Field::Element);
                }
                Projection::Deref => return None,
            }
        }
        Some(path)
    }

    fn invalidate(&mut self, function: usize, place: &Place) -> bool {
        let index = place.local.0 as usize;
        if !self.functions[function].tracked[index] {
            return false;
        }
        let value = self.functions[function].locals[index].clone();
        let mut changed = self.expose(&value);
        changed |= self.functions[function].locals[index].merge(&Value::unknown());
        changed
    }

    fn expose(&mut self, value: &Value) -> bool {
        let mut targets = BTreeSet::<Target>::new();
        value.expose(&mut targets);
        let mut changed = false;
        for target in targets {
            let function = &mut self.functions[target.function as usize];
            for index in 0..self.module.functions[target.function as usize].param_count {
                if function.tracked[index] {
                    changed |= function.locals[index].merge(&Value::unknown());
                }
            }
        }
        changed
    }
}

fn needs_targets(module: &MirModule) -> bool {
    module.functions.iter().any(|function| {
        function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                let (Statement::Assign { value, .. } | Statement::Eval { value, .. }) = statement
                else {
                    return false;
                };
                match value {
                    Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. } => true,
                    Rvalue::Call {
                        callee: CallTarget::Extern { .. },
                        params,
                        ..
                    } => params.iter().any(|ty| matches!(ty, Type::Proc { .. })),
                    _ => false,
                }
            })
        })
    })
}
