//! Conservative runtime effects over validated MIR, shared by compiler clients.

use std::collections::VecDeque;

use ysa_diagnostics::Span;
use ysa_mir::{FunctionId, MirModule, MirValidationError, validate_mir};

mod collect;
mod graph;
mod targets;
#[cfg(test)]
mod targets_tests;
mod targets_types;
mod targets_value;
#[cfg(test)]
mod tests;

/// An observable operation, or a boundary whose effects remain unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RuntimeEffect {
    /// Requests dynamic storage, including thread or GC initialization.
    Allocation,
    /// Releases or replaces dynamic storage.
    Deallocation,
    /// Explicit collection or a call that permits a GC safepoint.
    Collection,
    /// Writes through a pointer, slice, or unknown-size array.
    ReferenceWrite,
    /// Atomic access, volatile writes, or thread synchronization.
    Synchronization,
    /// A volatile read may observe device or externally managed state.
    VolatileRead,
    /// Starts or joins a managed thread.
    Thread,
    /// Can report and terminate through an assertion failure.
    Assertion,
    /// A native call without an effect contract.
    ExternalCall,
    /// A procedure-pointer call without a resolved target.
    IndirectCall,
    /// A dynamic protocol call without resolved method targets.
    DynamicDispatch,
    /// Inline assembly without an effect contract.
    Assembly,
}

impl RuntimeEffect {
    const ALL: [Self; 12] = [
        Self::Allocation,
        Self::Deallocation,
        Self::Collection,
        Self::ReferenceWrite,
        Self::Synchronization,
        Self::VolatileRead,
        Self::Thread,
        Self::Assertion,
        Self::ExternalCall,
        Self::IndirectCall,
        Self::DynamicDispatch,
        Self::Assembly,
    ];
}

/// A compact set of effects. Missing known effects do not resolve unknown boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimeEffectSet(u16);

impl RuntimeEffectSet {
    /// Reports whether the set contains an effect.
    #[must_use]
    pub fn contains(self, effect: RuntimeEffect) -> bool {
        self.0 & (1 << effect as u8) != 0
    }

    /// Reports unresolved calls or inline assembly.
    /// Module-level assembly is reported separately by [`RuntimeEffects`].
    /// A trusted recursion contract does not resolve these effects.
    #[must_use]
    pub fn has_unknown_effects(self) -> bool {
        [
            RuntimeEffect::ExternalCall,
            RuntimeEffect::IndirectCall,
            RuntimeEffect::DynamicDispatch,
            RuntimeEffect::Assembly,
        ]
        .into_iter()
        .any(|effect| self.contains(effect))
    }

    /// Iterates effects in a stable order without allocation.
    pub fn iter(self) -> impl Iterator<Item = RuntimeEffect> {
        RuntimeEffect::ALL
            .into_iter()
            .filter(move |effect| self.contains(*effect))
    }

    fn insert(&mut self, effect: RuntimeEffect) {
        self.0 |= 1 << effect as u8;
    }

    fn extend(&mut self, other: Self) -> bool {
        let previous = self.0;
        self.0 |= other.0;
        self.0 != previous
    }
}

/// The relationship between a procedure and a known runtime target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectCallKind {
    /// A possible synchronous call, which contributes to call-stack recursion.
    Call,
    /// A worker entry, which contributes effects but starts a separate stack.
    ThreadEntry,
}

/// A resolved edge with its original call span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectCall {
    /// Calling procedure.
    pub caller: FunctionId,
    /// Called procedure or worker entry.
    pub callee: FunctionId,
    /// Original call or spawn span in the caller's source.
    pub span: Span,
    /// Stack relationship of this edge.
    pub kind: EffectCallKind,
}

/// A direct operation responsible for one effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectSite {
    /// Procedure containing the operation.
    pub function: FunctionId,
    /// Original operation span.
    pub span: Span,
    /// Effect produced by the operation.
    pub effect: RuntimeEffect,
}

/// Why one boundary leaves recursion unproven.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecursionCause {
    /// A native call whose declaration lacks a `.non_recursive` contract.
    NativeCall,
    /// Inline assembly whose option array lacks a `.non_recursive` contract.
    Assembly,
    /// A procedure-pointer call without a resolved target.
    UnresolvedProcedurePointer,
    /// A protocol call without resolved method targets.
    UnresolvedProtocolCall,
}

impl RecursionCause {
    /// Returns the explanation used in a policy diagnostic.
    #[must_use]
    pub const fn explanation(self) -> &'static str {
        match self {
            Self::NativeCall => "a native call without a `.non_recursive` contract",
            Self::Assembly => "inline assembly without a `.non_recursive` contract",
            Self::UnresolvedProcedurePointer => "an unresolved procedure-pointer call",
            Self::UnresolvedProtocolCall => "an unresolved protocol call",
        }
    }
}

/// One boundary that prevents a complete recursion proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecursionSite {
    /// Procedure containing the boundary.
    pub function: FunctionId,
    /// Original operation span.
    pub span: Span,
    /// Reason recursion remains unproven.
    pub cause: RecursionCause,
}

/// Direct operations, outgoing edges, and the transitive effect set for one procedure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FunctionEffects {
    /// Direct effects in MIR traversal order.
    pub direct: Vec<EffectSite>,
    /// Resolved calls and worker entries in MIR traversal order.
    pub calls: Vec<EffectCall>,
    /// Boundaries that leave recursion unproven, in MIR traversal order.
    /// Empty when a trusted contract or a resolved target settles every site.
    pub recursion_sites: Vec<RecursionSite>,
    /// Effects of this procedure and all its resolved targets.
    pub transitive: RuntimeEffectSet,
}

/// A shortest resolved call path to a direct effect, for future policy diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectTrace {
    /// Calls from the requested root to the responsible procedure.
    pub calls: Vec<EffectCall>,
    /// Direct operation at the end of the path.
    pub operation: EffectSite,
}

/// Shared runtime analysis. This result does not enforce a build policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeEffects {
    /// Summaries indexed by the input module's function IDs.
    pub functions: Vec<FunctionEffects>,
    /// Strongly connected groups containing synchronous recursion.
    /// Members and groups use function-ID order; groups are not ordered call paths.
    pub recursive_components: Vec<Vec<FunctionId>>,
    /// Global assembly without a trusted recursion contract. Its other effects
    /// stay unknown. MIR retains its text without per-directive source spans.
    pub has_uncontracted_global_asm: bool,
}

impl RuntimeEffects {
    /// Finds a shortest witness through known calls, including worker entries.
    /// Returns `None` for an absent effect or an invalid function ID.
    #[must_use]
    pub fn trace(&self, root: FunctionId, effect: RuntimeEffect) -> Option<EffectTrace> {
        if !self
            .functions
            .get(root.0 as usize)?
            .transitive
            .contains(effect)
        {
            return None;
        }
        let mut visited = vec![false; self.functions.len()];
        let mut parents: Vec<Option<EffectCall>> = vec![None; self.functions.len()];
        let mut queue = VecDeque::from([root]);
        visited[root.0 as usize] = true;
        while let Some(function) = queue.pop_front() {
            let summary = &self.functions[function.0 as usize];
            if let Some(operation) = summary.direct.iter().find(|site| site.effect == effect) {
                let mut calls = Vec::new();
                let mut current = function;
                while let Some(call) = parents[current.0 as usize] {
                    calls.push(call);
                    current = call.caller;
                }
                calls.reverse();
                return Some(EffectTrace {
                    calls,
                    operation: *operation,
                });
            }
            for call in &summary.calls {
                let index = call.callee.0 as usize;
                if !visited[index] {
                    visited[index] = true;
                    parents[index] = Some(*call);
                    queue.push_back(call.callee);
                }
            }
        }
        None
    }
}

/// Computes transitive effects, located witnesses, and synchronous recursion groups.
/// Unresolved native, indirect, protocol, and assembly effects remain explicit.
///
/// # Errors
/// Returns a located MIR validation error when the input is malformed.
pub fn analyze_runtime_effects(module: &MirModule) -> Result<RuntimeEffects, MirValidationError> {
    validate_mir(module)?;
    let mut functions = collect::collect(module)?;
    graph::propagate(&mut functions);
    Ok(RuntimeEffects {
        recursive_components: graph::recursive_components(&functions),
        functions,
        has_uncontracted_global_asm: module
            .global_asm
            .iter()
            .any(|line| !line.contract.trusted()),
    })
}
