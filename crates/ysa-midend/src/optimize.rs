use std::fmt;

use ysa_diagnostics::Span;
use ysa_mir::{
    LocalId, MirFunction, MirModule, MirValidationError, Rvalue, Statement, validate_mir,
};

/// A structural failure encountered before, during, or after MIR optimization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirOptimizationError {
    /// Source file containing the affected MIR, when known.
    pub source_path: Option<String>,
    /// Source range whose MIR could not be optimized, when known.
    pub span: Option<Span>,
    /// Canonical function name, when the failure belongs to one function.
    pub function: Option<String>,
    /// Concise invariant failure.
    pub message: String,
}

impl fmt::Display for MirOptimizationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(function) = &self.function {
            write!(
                formatter,
                "MIR optimization failed in function `{function}`: {}",
                self.message
            )
        } else {
            write!(formatter, "MIR optimization failed: {}", self.message)
        }
    }
}

impl std::error::Error for MirOptimizationError {}

impl From<MirValidationError> for MirOptimizationError {
    fn from(error: MirValidationError) -> Self {
        Self {
            source_path: error.source_path,
            span: error.span,
            function: error.function,
            message: error.message,
        }
    }
}

/// Applies deterministic dead-assignment removal and local compaction in place.
///
/// # Errors
/// Returns a located validation error for malformed input or an invalid rewrite.
pub fn optimize(mut module: MirModule) -> Result<MirModule, MirOptimizationError> {
    validate_mir(&module)?;
    for function in &mut module.functions {
        remove_dead_assignments(function);
        if let Err(mut error) = compact_locals(function) {
            error.source_path = function.source_path().map(str::to_owned);
            return Err(error);
        }
    }
    validate_mir(&module)?;
    Ok(module)
}

fn removable_assignment(statement: &Statement, param_count: usize) -> Option<(LocalId, &Rvalue)> {
    if let Statement::Assign { target, value, .. } = statement
        && target.projections.is_empty()
        && target.local.0 as usize >= param_count
        && rvalue_is_discardable(value)
    {
        Some((target.local, value))
    } else {
        None
    }
}

fn remove_dead_assignments(function: &mut MirFunction) {
    let mut live = vec![false; function.locals.len()];
    let mut pending = Vec::new();
    // Linked definition lists use two flat arenas instead of one allocation per local.
    let mut heads = vec![None; function.locals.len()];
    let mut definitions = Vec::new();
    let mark = |local: LocalId, live: &mut [bool], pending: &mut Vec<LocalId>| {
        let slot = &mut live[local.0 as usize];
        if !*slot {
            *slot = true;
            pending.push(local);
        }
    };
    for block in &function.blocks {
        for statement in &block.statements {
            if let Some((target, value)) = removable_assignment(statement, function.param_count) {
                let head = &mut heads[target.0 as usize];
                definitions.push((value, *head));
                *head = Some(definitions.len() - 1);
            } else {
                statement.visit_local_uses(|local| mark(local, &mut live, &mut pending));
            }
        }
        block
            .terminator
            .visit_locals(|local| mark(local, &mut live, &mut pending));
    }
    // Each live local and its definitions are visited once, including cycles and
    // definitions in other blocks. No repeated whole-function fixed-point scans.
    while let Some(local) = pending.pop() {
        let mut next = heads[local.0 as usize];
        while let Some(index) = next {
            let (value, previous) = definitions[index];
            value.visit_locals(|local| mark(local, &mut live, &mut pending));
            next = previous;
        }
    }
    for block in &mut function.blocks {
        block.statements.retain(|statement| {
            removable_assignment(statement, function.param_count)
                .is_none_or(|(target, _)| live[target.0 as usize])
        });
    }
}

fn rvalue_is_discardable(value: &Rvalue) -> bool {
    use ysa_sema::BinaryOp;
    let discardable = match value {
        Rvalue::TypeTrace { .. }
        | Rvalue::Use { .. }
        | Rvalue::AtomicInit { .. }
        | Rvalue::Compare { .. }
        | Rvalue::Not { .. }
        | Rvalue::AggregateStruct { .. }
        | Rvalue::ArraySplat { .. }
        | Rvalue::Variant { .. }
        | Rvalue::AddressOf { .. }
        | Rvalue::Closure { .. }
        | Rvalue::ProtocolObject { .. } => true,
        Rvalue::Binary { op, .. } => match op {
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Rem
            | BinaryOp::BitShl
            | BinaryOp::BitShr => false,
            BinaryOp::FloatAdd
            | BinaryOp::FloatSub
            | BinaryOp::FloatMul
            | BinaryOp::FloatDiv
            | BinaryOp::FloatRem
            | BinaryOp::AddWrap
            | BinaryOp::SubWrap
            | BinaryOp::MulWrap
            | BinaryOp::AddSat
            | BinaryOp::SubSat
            | BinaryOp::MulSat
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::BitRotL
            | BinaryOp::BitRotR => true,
        },
        Rvalue::Assert { .. }
        | Rvalue::Cast { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. }
        | Rvalue::VolatileLoad { .. }
        | Rvalue::VolatileStore { .. }
        | Rvalue::MemCopy { .. }
        | Rvalue::MemSet { .. }
        | Rvalue::GcEnable { .. }
        | Rvalue::InitGc { .. }
        | Rvalue::GcSpawn { .. }
        | Rvalue::GcJoin { .. }
        | Rvalue::Call { .. }
        | Rvalue::CallPtr { .. }
        | Rvalue::ProtocolCall { .. }
        | Rvalue::SliceIndex { .. }
        | Rvalue::SliceRange { .. }
        | Rvalue::SliceFromPtr { .. } => false,
    };
    // A discarded result must not hide a memory access or a bounds/payload check.
    discardable
        && value
            .try_visit_places(&mut |place| {
                if place.projections.is_empty() {
                    Ok(())
                } else {
                    Err(())
                }
            })
            .is_ok()
}

fn compact_locals(function: &mut MirFunction) -> Result<(), MirOptimizationError> {
    let mut kept = vec![false; function.locals.len()];
    kept[..function.param_count].fill(true);
    for block in &function.blocks {
        for statement in &block.statements {
            statement.visit_locals(|local| kept[local.0 as usize] = true);
        }
        block
            .terminator
            .visit_locals(|local| kept[local.0 as usize] = true);
    }
    // Most functions already have dense locals. Avoid building a map or walking
    // their instructions again when no local was removed.
    if kept.iter().all(|keep| *keep) {
        return Ok(());
    }
    let mut next = 0u32;
    let mut remap = vec![None; kept.len()];
    for (keep, slot) in kept.iter().zip(&mut remap) {
        if *keep {
            *slot = Some(LocalId(next));
            next = next.checked_add(1).ok_or_else(|| MirOptimizationError {
                source_path: None,
                span: None,
                function: Some(function.canonical_path.mangle()),
                message: "local identifier space exhausted while compacting locals".into(),
            })?;
        }
    }
    let function_name = function.canonical_path.mangle();
    let rewrite = |place: &mut ysa_mir::Place, span| -> Result<(), MirOptimizationError> {
        place.try_visit_locals_mut(&mut |local| {
            *local = remap
                .get(local.0 as usize)
                .copied()
                .flatten()
                .ok_or_else(|| MirOptimizationError {
                    source_path: None,
                    span,
                    function: Some(function_name.clone()),
                    message: format!("missing compacted local mapping for `{}`", local.0),
                })?;
            Ok(())
        })
    };
    for block in &mut function.blocks {
        for statement in &mut block.statements {
            let span = match statement {
                Statement::Assign { source, .. }
                | Statement::Eval { source, .. }
                | Statement::Asm { source, .. } => Some(source.span),
            };
            statement.try_visit_places_mut(&mut |place| rewrite(place, span))?;
        }
        let span = match &block.terminator {
            ysa_mir::Terminator::Return { source, .. } => source.map(|source| source.span),
            ysa_mir::Terminator::Switch { source, .. }
            | ysa_mir::Terminator::Unreachable { source }
            | ysa_mir::Terminator::NoArmMatched { source } => Some(source.span),
            ysa_mir::Terminator::Goto { .. } => None,
        };
        block
            .terminator
            .try_visit_places_mut(&mut |place| rewrite(place, span))?;
    }
    let mut index = 0;
    function.locals.retain(|_| {
        let keep = kept[index];
        index += 1;
        keep
    });
    Ok(())
}
