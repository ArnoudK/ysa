//! Classify MIR operations without guessing effects from library or allocator names.

use ysa_diagnostics::Span;
use ysa_mir::{
    CallTarget, FunctionId, MirFunction, MirModule, MirValidationError, Place, Projection, Rvalue,
    Statement, Terminator,
};
use ysa_sema::{RecursionContract, Type};

use super::targets::Targets;
use super::targets_value::TargetSet;
use super::{
    EffectCall, EffectCallKind, EffectSite, FunctionEffects, RecursionCause, RecursionSite,
    RuntimeEffect,
};

pub(super) fn collect(module: &MirModule) -> Result<Vec<FunctionEffects>, MirValidationError> {
    let count = u32::try_from(module.functions.len()).map_err(|_| MirValidationError {
        source_path: module.source_path.clone(),
        span: None,
        function: None,
        block: None,
        message: "runtime effect analysis exceeds the function ID limit".into(),
    })?;
    let targets = Targets::analyze(module);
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
                        Statement::Asm {
                            source, contract, ..
                        } => {
                            summary.add_boundary(
                                id,
                                source.span,
                                RuntimeEffect::Assembly,
                                *contract,
                                RecursionCause::Assembly,
                            );
                        }
                        Statement::Assign {
                            source,
                            target,
                            value,
                        } => {
                            if writes_reference(module, function, target, source.span)? {
                                summary.add(id, source.span, RuntimeEffect::ReferenceWrite);
                            }
                            summary.collect_rvalue(id, value, &targets);
                        }
                        Statement::Eval { value, .. } => {
                            summary.collect_rvalue(id, value, &targets);
                        }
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

    /// Records a boundary effect and the recursion site it leaves unproven.
    ///
    /// A trusted `.non_recursive` contract settles only the call-stack question.
    /// The boundary's own effects stay unknown, so the effect is always recorded.
    fn add_boundary(
        &mut self,
        function: FunctionId,
        span: Span,
        effect: RuntimeEffect,
        contract: RecursionContract,
        cause: RecursionCause,
    ) {
        self.add(function, span, effect);
        if contract.trusted() {
            return;
        }
        let site = RecursionSite {
            function,
            span,
            cause,
        };
        if self.recursion_sites.last() != Some(&site) {
            self.recursion_sites.push(site);
        }
    }

    /// Records a native call and the recursion its declaration leaves unproven.
    fn add_native_call(&mut self, function: FunctionId, span: Span, contract: RecursionContract) {
        self.add_boundary(
            function,
            span,
            RuntimeEffect::ExternalCall,
            contract,
            RecursionCause::NativeCall,
        );
    }

    /// Records a procedure-pointer call whose complete target set is unknown.
    fn add_procedure_pointer_call(&mut self, function: FunctionId, span: Span) {
        self.add_boundary(
            function,
            span,
            RuntimeEffect::IndirectCall,
            RecursionContract::Unknown,
            RecursionCause::UnresolvedProcedurePointer,
        );
    }

    /// Records a protocol call whose complete method target set is unknown.
    fn add_protocol_call(&mut self, function: FunctionId, span: Span) {
        self.add_boundary(
            function,
            span,
            RuntimeEffect::DynamicDispatch,
            RecursionContract::Unknown,
            RecursionCause::UnresolvedProtocolCall,
        );
    }

    fn call(&mut self, origin: FunctionId, target: FunctionId, span: Span, kind: EffectCallKind) {
        self.calls.push(EffectCall {
            caller: origin,
            callee: target,
            span,
            kind,
        });
    }

    fn add_targets(
        &mut self,
        function: FunctionId,
        span: Span,
        targets: &TargetSet,
        protocol: bool,
    ) {
        for target in &targets.functions {
            self.call(
                function,
                FunctionId(target.function),
                span,
                EffectCallKind::Call,
            );
        }
        if targets.unknown || targets.functions.is_empty() {
            if protocol {
                self.add_protocol_call(function, span);
            } else {
                self.add_procedure_pointer_call(function, span);
            }
        }
    }

    fn collect_rvalue(&mut self, function: FunctionId, value: &Rvalue, targets: &Targets<'_>) {
        use RuntimeEffect as E;
        let span = value.source().span;
        let effects: &[RuntimeEffect] = match value {
            Rvalue::Assert { .. } => &[E::Assertion],
            Rvalue::GcEnable { .. } => &[E::Collection],
            Rvalue::InitGc { .. } => &[E::Allocation, E::Collection],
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
                callee,
                safepoint,
                args,
                params,
                ..
            } => {
                if *safepoint {
                    self.add(function, span, E::Collection);
                }
                match callee {
                    CallTarget::Function(callee) => {
                        self.call(function, *callee, span, EffectCallKind::Call);
                        &[]
                    }
                    CallTarget::Extern { contract, .. } => {
                        self.add_native_call(function, span, *contract);
                        for (arg, param) in args.iter().zip(params.iter()) {
                            if !matches!(param, Type::Proc { .. }) {
                                continue;
                            }
                            self.add_targets(
                                function,
                                span,
                                &targets.procedure_targets(function.0 as usize, arg),
                                false,
                            );
                        }
                        &[]
                    }
                }
            }
            Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. } => {
                self.add_targets(
                    function,
                    span,
                    &targets.call_targets(function.0 as usize, value),
                    matches!(value, Rvalue::ProtocolCall { .. }),
                );
                &[]
            }
            Rvalue::Use { .. }
            | Rvalue::AtomicInit { .. }
            | Rvalue::Binary { .. }
            | Rvalue::Compare { .. }
            | Rvalue::Not { .. }
            | Rvalue::AggregateStruct { .. }
            | Rvalue::ArraySplat { .. }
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

pub(super) fn reachable_blocks(function: &MirFunction) -> Vec<bool> {
    let mut reachable = vec![false; function.blocks.len()];
    let mut stack = vec![0];
    while let Some(index) = stack.pop() {
        if reachable[index] {
            continue;
        }
        reachable[index] = true;
        match &function.blocks[index].terminator {
            Terminator::Goto { target, .. } => stack.push(target.0 as usize),
            Terminator::Switch {
                arms, otherwise, ..
            } => {
                stack.extend(arms.iter().map(|(_, target)| target.0 as usize));
                stack.extend(otherwise.iter().map(|target| target.0 as usize));
            }
            Terminator::Return { .. }
            | Terminator::Unreachable { .. }
            | Terminator::NoArmMatched { .. } => {}
        }
    }
    reachable
}
