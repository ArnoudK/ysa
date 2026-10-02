//! Classify MIR operations without guessing effects from library or allocator names.

use ysa_diagnostics::Span;
use ysa_mir::{
    CallTarget, Constant, FunctionId, MirFunction, MirModule, MirValidationError, Operand, Place,
    Projection, Rvalue, Statement, Terminator,
};
use ysa_sema::{AllocatorKind, Type};

use super::{EffectCall, EffectCallKind, EffectSite, FunctionEffects, RuntimeEffect};

pub(super) fn collect(module: &MirModule) -> Result<Vec<FunctionEffects>, MirValidationError> {
    let count = u32::try_from(module.functions.len()).map_err(|_| MirValidationError {
        source_path: module.source_path.clone(),
        span: None,
        function: None,
        block: None,
        message: "runtime effect analysis exceeds the function ID limit".into(),
    })?;
    (0..count)
        .map(|index| {
            let id = FunctionId(index);
            let function = &module.functions[index as usize];
            let mut summary = FunctionEffects::default();
            let reachable = reachable_blocks(function);
            for (index, block) in function.blocks.iter().enumerate() {
                if !reachable[index] {
                    continue;
                }
                for statement in &block.statements {
                    match statement {
                        Statement::Asm { source, .. } => {
                            summary.add(id, source.span, RuntimeEffect::Assembly);
                        }
                        Statement::Assign {
                            source,
                            target,
                            value,
                        } => {
                            if writes_reference(module, function, target, source.span)? {
                                summary.add(id, source.span, RuntimeEffect::ReferenceWrite);
                            }
                            summary.collect_rvalue(id, value);
                        }
                        Statement::Eval { value, .. } => summary.collect_rvalue(id, value),
                    }
                }
            }
            Ok(summary)
        })
        .collect()
}

impl FunctionEffects {
    fn add(&mut self, function: FunctionId, span: Span, effect: RuntimeEffect) {
        let site = EffectSite {
            function,
            span,
            effect,
        };
        if self.direct.last() != Some(&site) {
            self.direct.push(site);
        }
        self.transitive.insert(effect);
    }

    fn call(&mut self, origin: FunctionId, target: FunctionId, span: Span, kind: EffectCallKind) {
        self.calls.push(EffectCall {
            caller: origin,
            callee: target,
            span,
            kind,
        });
    }

    fn collect_rvalue(&mut self, function: FunctionId, value: &Rvalue) {
        use RuntimeEffect as E;
        let span = value.source().span;
        let effects: &[RuntimeEffect] = match value {
            Rvalue::Assert { .. } => &[E::Assertion],
            Rvalue::Alloc {
                allocator_value, ..
            } => allocation_effects(allocator_value),
            Rvalue::Realloc {
                allocator_value, ..
            } => {
                self.add(function, span, E::Deallocation);
                allocation_effects(allocator_value)
            }
            Rvalue::Free { .. } => &[E::Deallocation],
            Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => &[E::Allocation, E::Collection],
            Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => &[E::ReferenceWrite],
            Rvalue::AtomicLoad { .. } => &[E::Synchronization],
            Rvalue::VolatileLoad { .. } => &[E::VolatileRead],
            Rvalue::AtomicStore { .. }
            | Rvalue::AtomicRmw { .. }
            | Rvalue::AtomicCompareExchange { .. }
            | Rvalue::VolatileStore { .. } => &[E::ReferenceWrite, E::Synchronization],
            Rvalue::GcSpawn {
                function: entry, ..
            } => {
                self.call(function, *entry, span, EffectCallKind::ThreadEntry);
                &[
                    E::Allocation,
                    E::Thread,
                    E::ReferenceWrite,
                    E::Synchronization,
                ]
            }
            Rvalue::GcJoin { .. } => &[E::Thread, E::Deallocation, E::Synchronization],
            Rvalue::Call {
                callee, safepoint, ..
            } => {
                if *safepoint {
                    self.add(function, span, E::Collection);
                }
                match callee {
                    CallTarget::Function(callee) => {
                        self.call(function, *callee, span, EffectCallKind::Call);
                        &[]
                    }
                    CallTarget::Extern(_) => &[E::ExternalCall],
                }
            }
            Rvalue::CallPtr {
                callee:
                    Operand::Const(Constant::ProcRef {
                        function: target, ..
                    }),
                ..
            } => {
                self.call(function, *target, span, EffectCallKind::Call);
                &[]
            }
            Rvalue::CallPtr { .. } => &[E::IndirectCall],
            Rvalue::ProtocolCall { .. } => &[E::DynamicDispatch],
            Rvalue::Use { .. }
            | Rvalue::AtomicInit { .. }
            | Rvalue::Binary { .. }
            | Rvalue::Compare { .. }
            | Rvalue::Not { .. }
            | Rvalue::AggregateStruct { .. }
            | Rvalue::Variant { .. }
            | Rvalue::AddressOf { .. }
            | Rvalue::Cast { .. }
            | Rvalue::SliceIndex { .. }
            | Rvalue::SliceFromPtr { .. }
            | Rvalue::SliceRange { .. }
            | Rvalue::TypeTrace { .. }
            | Rvalue::Closure { .. }
            | Rvalue::ProtocolObject { .. } => &[],
        };
        for effect in effects {
            self.add(function, span, *effect);
        }
    }
}

fn allocation_effects(allocator: &Operand) -> &'static [RuntimeEffect] {
    use RuntimeEffect as E;
    match allocator {
        Operand::Const(Constant::Allocator(AllocatorKind::Stack)) => &[E::StackAllocation],
        Operand::Const(Constant::Allocator(AllocatorKind::Gc)) => &[E::Allocation, E::Collection],
        Operand::Const(Constant::Allocator(AllocatorKind::C | AllocatorKind::Arena)) => {
            &[E::Allocation]
        }
        // A runtime-selected allocator can use any built-in backing strategy.
        _ => &[E::Allocation, E::StackAllocation, E::Collection],
    }
}

fn writes_reference(
    module: &MirModule,
    function: &MirFunction,
    place: &Place,
    span: Span,
) -> Result<bool, MirValidationError> {
    for (index, projection) in place.projections.iter().enumerate() {
        match projection {
            Projection::Deref => return Ok(true),
            Projection::Index(_) => {
                let root = &function.locals[place.local.0 as usize].ty;
                let base = module
                    .project_place_type(root, &place.projections[..index])
                    .map_err(|error| MirValidationError {
                        source_path: Some(function.canonical_path.module.display().to_owned()),
                        span: Some(span),
                        function: Some(function.name.clone()),
                        block: None,
                        message: error.to_string(),
                    })?;
                if !matches!(base, Type::FixedArray { .. }) {
                    return Ok(true);
                }
            }
            Projection::Field(_) => {}
        }
    }
    Ok(false)
}

fn reachable_blocks(function: &MirFunction) -> Vec<bool> {
    let mut reachable = vec![false; function.blocks.len()];
    let mut stack = vec![0];
    while let Some(index) = stack.pop() {
        if reachable[index] {
            continue;
        }
        reachable[index] = true;
        match &function.blocks[index].terminator {
            Terminator::Goto { target } => stack.push(target.0 as usize),
            Terminator::Switch {
                arms, otherwise, ..
            } => {
                stack.extend(arms.iter().map(|(_, target)| target.0 as usize));
                stack.extend(otherwise.iter().map(|target| target.0 as usize));
            }
            Terminator::Return { .. } | Terminator::Unreachable { .. } => {}
        }
    }
    reachable
}
