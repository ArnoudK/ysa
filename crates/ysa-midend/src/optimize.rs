use std::fmt;

use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlock, LocalId, MirAsmDirection, MirFunction, MirModule, MirValidationError, Operand,
    Place, PlaceIndex, Projection, Rvalue, Statement, Terminator, validate_mir,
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

fn local_index(index: usize, function: &MirFunction) -> Result<u32, MirOptimizationError> {
    u32::try_from(index).map_err(|_| {
        function_error(
            function,
            None,
            "local arena exceeds the supported u32 identifier space",
        )
    })
}

/// Applies the complete deterministic MIR optimization pipeline.
///
/// # Errors
///
/// Returns a structured validation error when the input MIR is malformed or an
/// optimization pass produces malformed MIR.
pub fn optimize(module: MirModule) -> Result<MirModule, MirOptimizationError> {
    validate_mir(&module).map_err(MirOptimizationError::from)?;
    let MirModule {
        source_path,
        line_starts,
        structs,
        functions,
        global_asm,
    } = module;
    let mut optimized_functions = Vec::with_capacity(functions.len());
    for function in functions {
        match optimize_function(function) {
            Ok(function) => optimized_functions.push(function),
            Err(mut error) => {
                error.source_path = source_path;
                return Err(error);
            }
        }
    }
    let optimized = MirModule {
        global_asm,
        source_path,
        line_starts,
        structs,
        functions: optimized_functions,
    };
    validate_mir(&optimized).map_err(MirOptimizationError::from)?;
    Ok(optimized)
}

fn optimize_function(mut function: MirFunction) -> Result<MirFunction, MirOptimizationError> {
    remove_dead_pure_assignments(&mut function);
    compact_locals(function)
}

fn remove_dead_pure_assignments(function: &mut MirFunction) {
    loop {
        let used = used_locals(function);
        let mut changed = false;

        for block in &mut function.blocks {
            let before = block.statements.len();
            block.statements.retain(|statement| {
                !matches!(
                    statement,
                    Statement::Assign { target, value, .. }
                        if target.projections.is_empty()
                            && target.local.0 as usize >= function.param_count
                            && !local_set_contains(&used, target.local)
                            && rvalue_is_pure(value)
                )
            });
            changed |= block.statements.len() != before;
        }

        if !changed {
            break;
        }
    }
}

fn compact_locals(function: MirFunction) -> Result<MirFunction, MirOptimizationError> {
    let kept = kept_locals(&function)?;
    let mut next = local_index(function.param_count, &function)?;
    let mut remap = vec![None; function.locals.len()];
    let function_name = function.canonical_path.mangle();

    for (index, target) in remap.iter_mut().enumerate().take(function.locals.len()) {
        let local = LocalId(local_index(index, &function)?);
        if index < function.param_count {
            *target = Some(local);
        } else if local_set_contains(&kept, local) {
            *target = Some(LocalId(next));
            next = next.checked_add(1).ok_or_else(|| {
                function_error(
                    &function,
                    None,
                    "local identifier space exhausted while compacting locals",
                )
            })?;
        }
    }

    let locals = function
        .locals
        .into_iter()
        .enumerate()
        .filter_map(|(index, local)| remap[index].is_some().then_some(local))
        .collect();

    Ok(MirFunction {
        locals,
        blocks: function
            .blocks
            .into_iter()
            .map(|block| remap_block(block, &remap, &function_name))
            .collect::<Result<Vec<_>, _>>()?,
        ..function
    })
}

fn used_locals(function: &MirFunction) -> Vec<bool> {
    let mut used = local_set(function.locals.len());
    for block in &function.blocks {
        for statement in &block.statements {
            match statement {
                Statement::Assign { target, value, .. } => {
                    if !target.projections.is_empty() {
                        collect_place_locals(target, &mut used);
                    }
                    collect_rvalue_uses(value, &mut used);
                }
                Statement::Eval { value, .. } => {
                    collect_rvalue_uses(value, &mut used);
                }
                Statement::Asm { operands, .. } => {
                    for operand in operands {
                        if let Some(place) = &operand.place {
                            collect_place_locals(place, &mut used);
                        }
                        if !matches!(operand.direction, MirAsmDirection::Out) {
                            collect_operand_uses(&operand.value, &mut used);
                        }
                    }
                }
            }
        }
        match &block.terminator {
            Terminator::Return {
                value: Some(value), ..
            } => collect_operand_uses(value, &mut used),
            Terminator::Unreachable { .. }
            | Terminator::Return { value: None, .. }
            | Terminator::Goto { .. } => {}
            Terminator::Switch { discr, .. } => collect_operand_uses(discr, &mut used),
        }
    }
    used
}

fn kept_locals(function: &MirFunction) -> Result<Vec<bool>, MirOptimizationError> {
    let mut kept = local_set(function.locals.len());
    for index in 0..function.param_count {
        mark_local(&mut kept, LocalId(local_index(index, function)?));
    }

    for block in &function.blocks {
        for statement in &block.statements {
            match statement {
                Statement::Assign { target, value, .. } => {
                    collect_place_locals(target, &mut kept);
                    collect_rvalue_uses(value, &mut kept);
                }
                Statement::Eval { value, .. } => collect_rvalue_uses(value, &mut kept),
                Statement::Asm { operands, .. } => {
                    for operand in operands {
                        if let Some(place) = &operand.place {
                            collect_place_locals(place, &mut kept);
                        }
                        if !matches!(operand.direction, MirAsmDirection::Out) {
                            collect_operand_uses(&operand.value, &mut kept);
                        }
                    }
                }
            }
        }
        match &block.terminator {
            Terminator::Return {
                value: Some(value), ..
            } => collect_operand_uses(value, &mut kept),
            Terminator::Unreachable { .. }
            | Terminator::Return { value: None, .. }
            | Terminator::Goto { .. } => {}
            Terminator::Switch { discr, .. } => collect_operand_uses(discr, &mut kept),
        }
    }

    Ok(kept)
}

fn collect_memory_rvalue_uses(value: &Rvalue, locals: &mut [bool]) {
    match value {
        Rvalue::MemCopy {
            dst, src, count, ..
        } => {
            collect_operand_uses(dst, locals);
            collect_operand_uses(src, locals);
            if let Some(count) = count {
                collect_operand_uses(count, locals);
            }
        }
        Rvalue::MemSet { dst, value, .. } => {
            collect_operand_uses(dst, locals);
            collect_operand_uses(value, locals);
        }
        _ => {}
    }
}

fn collect_volatile_store_uses(value: &Rvalue, locals: &mut [bool]) {
    let Rvalue::VolatileStore { pointer, value, .. } = value else {
        return;
    };
    collect_operand_uses(pointer, locals);
    collect_operand_uses(value, locals);
}

#[expect(
    clippy::too_many_lines,
    reason = "rvalue use collection remains exhaustive"
)]
fn collect_rvalue_uses(value: &Rvalue, locals: &mut [bool]) {
    match value {
        Rvalue::Assert {
            condition, info, ..
        } => {
            collect_operand_uses(condition, locals);
            for capture in &info.captures {
                collect_operand_uses(&capture.snapshot, locals);
            }
        }
        Rvalue::Use { operand, .. }
        | Rvalue::AtomicInit { value: operand, .. }
        | Rvalue::AtomicLoad {
            pointer: operand, ..
        }
        | Rvalue::VolatileLoad {
            pointer: operand, ..
        }
        | Rvalue::Cast { value: operand, .. }
        | Rvalue::Not { operand, .. }
        | Rvalue::Closure {
            environment: operand,
            ..
        }
        | Rvalue::ProtocolObject {
            object: operand, ..
        } => collect_operand_uses(operand, locals),
        Rvalue::Binary { lhs, rhs, .. } | Rvalue::Compare { lhs, rhs, .. } => {
            collect_operand_uses(lhs, locals);
            collect_operand_uses(rhs, locals);
        }
        Rvalue::GcSpawn { gc, arg, out, .. } => {
            collect_operand_uses(gc, locals);
            collect_operand_uses(arg, locals);
            collect_operand_uses(out, locals);
        }
        Rvalue::GcJoin { gc, handle, .. } => {
            collect_operand_uses(gc, locals);
            collect_operand_uses(handle, locals);
        }
        Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => collect_atomic_rvalue_uses(value, locals),
        Rvalue::VolatileStore { .. } => collect_volatile_store_uses(value, locals),
        Rvalue::AggregateStruct { fields, .. } => {
            for field in fields {
                collect_operand_uses(field, locals);
            }
        }
        Rvalue::Variant { payload, .. } => {
            if let Some(payload) = payload {
                collect_operand_uses(payload, locals);
            }
        }
        Rvalue::AddressOf { place, .. } => collect_place_locals(place, locals),
        Rvalue::TypeTrace { .. } | Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } => {}
        Rvalue::Alloc {
            allocator_value,
            count,
            ..
        } => {
            collect_operand_uses(allocator_value, locals);
            collect_operand_uses(count, locals);
        }
        Rvalue::Realloc {
            allocator_value,
            value,
            count,
            ..
        } => {
            collect_operand_uses(allocator_value, locals);
            collect_operand_uses(value, locals);
            collect_operand_uses(count, locals);
        }
        Rvalue::Free {
            allocator_value,
            value,
            ..
        } => {
            collect_operand_uses(allocator_value, locals);
            collect_operand_uses(value, locals);
        }
        Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => collect_memory_rvalue_uses(value, locals),
        Rvalue::SliceIndex { slice, index, .. } => {
            collect_operand_uses(slice, locals);
            collect_operand_uses(index, locals);
        }
        Rvalue::SliceFromPtr { ptr, len, .. } => {
            collect_operand_uses(ptr, locals);
            collect_operand_uses(len, locals);
        }
        Rvalue::SliceRange {
            slice, start, end, ..
        } => {
            collect_operand_uses(slice, locals);
            collect_operand_uses(start, locals);
            if let Some(end) = end {
                collect_operand_uses(end, locals);
            }
        }
        Rvalue::Call { args, .. } => collect_call_uses(None, args, locals),
        Rvalue::CallPtr { callee, args, .. } => collect_call_uses(Some(callee), args, locals),
        Rvalue::ProtocolCall { object, args, .. } => {
            collect_call_uses(Some(object), args, locals);
        }
    }
}

fn collect_call_uses(receiver: Option<&Operand>, args: &[Operand], locals: &mut [bool]) {
    if let Some(receiver) = receiver {
        collect_operand_uses(receiver, locals);
    }
    for arg in args {
        collect_operand_uses(arg, locals);
    }
}

fn collect_atomic_rvalue_uses(value: &Rvalue, locals: &mut [bool]) {
    match value {
        Rvalue::AtomicStore { pointer, value, .. } | Rvalue::AtomicRmw { pointer, value, .. } => {
            collect_operand_uses(pointer, locals);
            collect_operand_uses(value, locals);
        }
        Rvalue::AtomicCompareExchange {
            pointer,
            expected,
            desired,
            ..
        } => {
            collect_operand_uses(pointer, locals);
            collect_operand_uses(expected, locals);
            collect_operand_uses(desired, locals);
        }
        _ => {}
    }
}

fn collect_operand_uses(operand: &Operand, locals: &mut [bool]) {
    if let Operand::Copy(place) = operand {
        collect_place_locals(place, locals);
    }
}

fn collect_place_locals(place: &Place, locals: &mut [bool]) {
    mark_local(locals, place.local);
    for projection in &place.projections {
        if let Projection::Index(PlaceIndex::Local(local)) = projection {
            mark_local(locals, *local);
        }
    }
}

fn local_set(len: usize) -> Vec<bool> {
    vec![false; len]
}

fn mark_local(locals: &mut [bool], local: LocalId) {
    if let Some(slot) = locals.get_mut(local.0 as usize) {
        *slot = true;
    }
}

fn local_set_contains(locals: &[bool], local: LocalId) -> bool {
    locals.get(local.0 as usize).copied().unwrap_or(false)
}

fn rvalue_is_pure(value: &Rvalue) -> bool {
    !matches!(
        value,
        Rvalue::Assert { .. }
            | Rvalue::Call { .. }
            | Rvalue::CallPtr { .. }
            | Rvalue::AtomicLoad { .. }
            | Rvalue::AtomicStore { .. }
            | Rvalue::AtomicRmw { .. }
            | Rvalue::AtomicCompareExchange { .. }
            | Rvalue::Alloc { .. }
            | Rvalue::Realloc { .. }
            | Rvalue::Free { .. }
            | Rvalue::GcSpawn { .. }
            | Rvalue::GcJoin { .. }
    )
}

fn rvalue_span(value: &Rvalue) -> Span {
    match value {
        Rvalue::Assert { source, .. }
        | Rvalue::Use { source, .. }
        | Rvalue::AtomicInit { source, .. }
        | Rvalue::AtomicLoad { source, .. }
        | Rvalue::VolatileLoad { source, .. }
        | Rvalue::VolatileStore { source, .. }
        | Rvalue::AtomicStore { source, .. }
        | Rvalue::AtomicRmw { source, .. }
        | Rvalue::AtomicCompareExchange { source, .. }
        | Rvalue::Binary { source, .. }
        | Rvalue::Compare { source, .. }
        | Rvalue::Not { source, .. }
        | Rvalue::AggregateStruct { source, .. }
        | Rvalue::Variant { source, .. }
        | Rvalue::AddressOf { source, .. }
        | Rvalue::Cast { source, .. }
        | Rvalue::SliceIndex { source, .. }
        | Rvalue::SliceFromPtr { source, .. }
        | Rvalue::SliceRange { source, .. }
        | Rvalue::MemCopy { source, .. }
        | Rvalue::MemSet { source, .. }
        | Rvalue::TypeTrace { source, .. }
        | Rvalue::GcEnable { source }
        | Rvalue::InitGc { source, .. }
        | Rvalue::GcSpawn { source, .. }
        | Rvalue::GcJoin { source, .. }
        | Rvalue::Alloc { source, .. }
        | Rvalue::Realloc { source, .. }
        | Rvalue::Free { source, .. }
        | Rvalue::Call { source, .. }
        | Rvalue::CallPtr { source, .. }
        | Rvalue::Closure { source, .. }
        | Rvalue::ProtocolObject { source, .. }
        | Rvalue::ProtocolCall { source, .. } => source.span,
    }
}

fn function_error(
    function: &MirFunction,
    span: Option<Span>,
    message: impl Into<String>,
) -> MirOptimizationError {
    named_function_error(&function.canonical_path.mangle(), span, message)
}

fn named_function_error(
    function_name: &str,
    span: Option<Span>,
    message: impl Into<String>,
) -> MirOptimizationError {
    MirOptimizationError {
        source_path: None,
        span,
        function: Some(function_name.to_string()),
        message: message.into(),
    }
}

fn remap_block(
    block: BasicBlock,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<BasicBlock, MirOptimizationError> {
    Ok(BasicBlock {
        id: block.id,
        statements: block
            .statements
            .into_iter()
            .map(|statement| remap_statement(statement, remap, function_name))
            .collect::<Result<Vec<_>, _>>()?,
        terminator: remap_terminator(block.terminator, remap, function_name)?,
    })
}

fn remap_statement(
    statement: Statement,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Statement, MirOptimizationError> {
    Ok(match statement {
        Statement::Assign {
            source,
            target,
            value,
        } => Statement::Assign {
            source,
            target: remap_place(target, remap, function_name, Some(source.span))?,
            value: remap_rvalue(value, remap, function_name)?,
        },
        Statement::Eval { source, value } => Statement::Eval {
            source,
            value: remap_rvalue(value, remap, function_name)?,
        },
        Statement::Asm {
            source,
            template,
            operands,
            clobbers,
            noreturn,
        } => {
            let mut remapped = Vec::with_capacity(operands.len());
            for operand in operands {
                let direction = operand.direction;
                remapped.push(ysa_mir::MirAsmOperand {
                    direction,
                    register: operand.register,
                    value: remap_operand(operand.value, remap, function_name, None)?,
                    place: operand
                        .place
                        .map(|place| remap_place(place, remap, function_name, Some(source.span)))
                        .transpose()?,
                });
            }
            Statement::Asm {
                source,
                template,
                operands: remapped,
                clobbers,
                noreturn,
            }
        }
    })
}

fn remap_terminator(
    terminator: Terminator,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Terminator, MirOptimizationError> {
    Ok(match terminator {
        Terminator::Unreachable { source } => Terminator::Unreachable { source },
        Terminator::Return { source, value } => Terminator::Return {
            source,
            value: value
                .map(|value| {
                    remap_operand(
                        value,
                        remap,
                        function_name,
                        source.map(|source| source.span),
                    )
                })
                .transpose()?,
        },
        Terminator::Goto { target } => Terminator::Goto { target },
        Terminator::Switch {
            source,
            discr,
            arms,
            otherwise,
        } => Terminator::Switch {
            source,
            discr: remap_operand(discr, remap, function_name, Some(source.span))?,
            arms,
            otherwise,
        },
    })
}

fn remap_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Rvalue, MirOptimizationError> {
    match value {
        value @ Rvalue::TypeTrace { .. } => Ok(value),
        Rvalue::Assert {
            source,
            condition,
            mut info,
        } => {
            for capture in &mut info.captures {
                capture.snapshot = remap_operand(
                    capture.snapshot.clone(),
                    remap,
                    function_name,
                    Some(capture.span),
                )?;
            }
            Ok(Rvalue::Assert {
                source,
                condition: remap_operand(condition, remap, function_name, Some(source.span))?,
                info,
            })
        }
        value @ (Rvalue::Use { .. }
        | Rvalue::Binary { .. }
        | Rvalue::Compare { .. }
        | Rvalue::AggregateStruct { .. }
        | Rvalue::Variant { .. }
        | Rvalue::AddressOf { .. }
        | Rvalue::Cast { .. }
        | Rvalue::Not { .. }
        | Rvalue::Closure { .. }
        | Rvalue::ProtocolObject { .. }) => remap_pure_rvalue(value, remap, function_name),
        value @ (Rvalue::GcEnable { .. }
        | Rvalue::InitGc { .. }
        | Rvalue::GcSpawn { .. }
        | Rvalue::GcJoin { .. }
        | Rvalue::Alloc { .. }
        | Rvalue::Realloc { .. }
        | Rvalue::Free { .. }) => remap_allocation_rvalue(value, remap, function_name),
        value @ (Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. }) => remap_atomic_rvalue(value, remap, function_name),
        value @ (Rvalue::MemCopy { .. }
        | Rvalue::MemSet { .. }
        | Rvalue::VolatileLoad { .. }
        | Rvalue::VolatileStore { .. }
        | Rvalue::SliceIndex { .. }
        | Rvalue::SliceFromPtr { .. }
        | Rvalue::SliceRange { .. }) => remap_memory_rvalue(value, remap, function_name),
        value @ (Rvalue::Call { .. } | Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. }) => {
            remap_call_rvalue(value, remap, function_name)
        }
    }
}

fn remap_pure_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Rvalue, MirOptimizationError> {
    let span = Some(rvalue_span(&value));
    Ok(match value {
        Rvalue::Use {
            source,
            ty,
            operand,
        } => Rvalue::Use {
            source,
            ty,
            operand: remap_operand(operand, remap, function_name, span)?,
        },
        Rvalue::Binary {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => Rvalue::Binary {
            source,
            ty,
            lhs: remap_operand(lhs, remap, function_name, span)?,
            op,
            rhs: remap_operand(rhs, remap, function_name, span)?,
        },
        Rvalue::Compare {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => Rvalue::Compare {
            source,
            ty,
            lhs: remap_operand(lhs, remap, function_name, span)?,
            op,
            rhs: remap_operand(rhs, remap, function_name, span)?,
        },
        value @ (Rvalue::AggregateStruct { .. } | Rvalue::Variant { .. }) => {
            remap_constructed_rvalue(value, remap, function_name, span)?
        }
        Rvalue::AddressOf { source, ty, place } => Rvalue::AddressOf {
            source,
            ty,
            place: remap_place(place, remap, function_name, span)?,
        },
        Rvalue::Cast {
            source,
            kind,
            ty,
            source_ty,
            value,
        } => Rvalue::Cast {
            source,
            kind,
            ty,
            source_ty,
            value: remap_operand(value, remap, function_name, span)?,
        },
        Rvalue::Not { source, operand } => Rvalue::Not {
            source,
            operand: remap_operand(operand, remap, function_name, span)?,
        },
        Rvalue::Closure {
            source,
            ty,
            function,
            environment,
        } => Rvalue::Closure {
            source,
            ty,
            function,
            environment: remap_operand(environment, remap, function_name, span)?,
        },
        Rvalue::ProtocolObject {
            source,
            ty,
            object,
            methods,
        } => Rvalue::ProtocolObject {
            source,
            ty,
            object: remap_operand(object, remap, function_name, span)?,
            methods,
        },
        _ => {
            return Err(named_function_error(
                function_name,
                span,
                "non-pure rvalue reached pure rvalue remapping",
            ));
        }
    })
}

fn remap_constructed_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
    span: Option<Span>,
) -> Result<Rvalue, MirOptimizationError> {
    Ok(match value {
        Rvalue::AggregateStruct { source, ty, fields } => Rvalue::AggregateStruct {
            source,
            ty,
            fields: fields
                .into_iter()
                .map(|field| remap_operand(field, remap, function_name, span))
                .collect::<Result<Vec<_>, _>>()?,
        },
        Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload,
        } => Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload: payload
                .map(|payload| remap_operand(payload, remap, function_name, span))
                .transpose()?,
        },
        _ => {
            return Err(named_function_error(
                function_name,
                span,
                "non-construction rvalue reached construction remapping",
            ));
        }
    })
}

fn remap_allocation_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Rvalue, MirOptimizationError> {
    let span = Some(rvalue_span(&value));
    Ok(match value {
        Rvalue::GcEnable { source } => Rvalue::GcEnable { source },
        Rvalue::InitGc { source, ty } => Rvalue::InitGc { source, ty },
        Rvalue::GcSpawn {
            source,
            gc,
            function,
            arg,
            out,
        } => Rvalue::GcSpawn {
            source,
            gc: remap_operand(gc, remap, function_name, span)?,
            function,
            arg: remap_operand(arg, remap, function_name, span)?,
            out: remap_operand(out, remap, function_name, span)?,
        },
        Rvalue::GcJoin { source, gc, handle } => Rvalue::GcJoin {
            source,
            gc: remap_operand(gc, remap, function_name, span)?,
            handle: remap_operand(handle, remap, function_name, span)?,
        },
        Rvalue::Alloc {
            source,
            allocator_value,
            ty,
            element_ty,
            count,
        } => Rvalue::Alloc {
            source,
            allocator_value: remap_operand(allocator_value, remap, function_name, span)?,
            ty,
            element_ty,
            count: remap_operand(count, remap, function_name, span)?,
        },
        Rvalue::Realloc {
            source,
            allocator_value,
            ty,
            value,
            count,
        } => Rvalue::Realloc {
            source,
            allocator_value: remap_operand(allocator_value, remap, function_name, span)?,
            ty,
            value: remap_operand(value, remap, function_name, span)?,
            count: remap_operand(count, remap, function_name, span)?,
        },
        Rvalue::Free {
            source,
            allocator_value,
            value,
        } => Rvalue::Free {
            source,
            allocator_value: remap_operand(allocator_value, remap, function_name, span)?,
            value: remap_operand(value, remap, function_name, span)?,
        },
        _ => {
            return Err(named_function_error(
                function_name,
                span,
                "non-allocation rvalue reached allocation rvalue remapping",
            ));
        }
    })
}

fn remap_memory_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Rvalue, MirOptimizationError> {
    let span = Some(rvalue_span(&value));
    Ok(match value {
        Rvalue::MemCopy {
            source,
            dst,
            src,
            count,
        } => Rvalue::MemCopy {
            source,
            dst: remap_operand(dst, remap, function_name, span)?,
            src: remap_operand(src, remap, function_name, span)?,
            count: count
                .map(|count| remap_operand(count, remap, function_name, span))
                .transpose()?,
        },
        Rvalue::MemSet { source, dst, value } => Rvalue::MemSet {
            source,
            dst: remap_operand(dst, remap, function_name, span)?,
            value: remap_operand(value, remap, function_name, span)?,
        },
        Rvalue::VolatileLoad {
            source,
            ty,
            pointer,
        } => Rvalue::VolatileLoad {
            source,
            ty,
            pointer: remap_operand(pointer, remap, function_name, span)?,
        },
        Rvalue::VolatileStore {
            source,
            ty,
            pointer,
            value,
        } => Rvalue::VolatileStore {
            source,
            ty,
            pointer: remap_operand(pointer, remap, function_name, span)?,
            value: remap_operand(value, remap, function_name, span)?,
        },
        Rvalue::SliceIndex {
            source,
            element_ty,
            slice,
            index,
        } => Rvalue::SliceIndex {
            source,
            element_ty,
            slice: remap_operand(slice, remap, function_name, span)?,
            index: remap_operand(index, remap, function_name, span)?,
        },
        Rvalue::SliceFromPtr {
            source,
            ty,
            ptr,
            len,
        } => Rvalue::SliceFromPtr {
            source,
            ty,
            ptr: remap_operand(ptr, remap, function_name, span)?,
            len: remap_operand(len, remap, function_name, span)?,
        },
        Rvalue::SliceRange {
            source,
            ty,
            slice,
            start,
            end,
        } => Rvalue::SliceRange {
            source,
            ty,
            slice: remap_operand(slice, remap, function_name, span)?,
            start: remap_operand(start, remap, function_name, span)?,
            end: end
                .map(|end| remap_operand(end, remap, function_name, span))
                .transpose()?,
        },
        _ => {
            return Err(named_function_error(
                function_name,
                span,
                "non-memory rvalue reached memory rvalue remapping",
            ));
        }
    })
}

fn remap_atomic_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Rvalue, MirOptimizationError> {
    let span = Some(rvalue_span(&value));
    Ok(match value {
        Rvalue::AtomicInit { source, ty, value } => Rvalue::AtomicInit {
            source,
            ty,
            value: remap_operand(value, remap, function_name, span)?,
        },
        Rvalue::AtomicLoad {
            source,
            ty,
            pointer,
            order,
        } => Rvalue::AtomicLoad {
            source,
            ty,
            pointer: remap_operand(pointer, remap, function_name, span)?,
            order,
        },
        Rvalue::AtomicStore {
            source,
            ty,
            pointer,
            value,
            order,
        } => Rvalue::AtomicStore {
            source,
            ty,
            pointer: remap_operand(pointer, remap, function_name, span)?,
            value: remap_operand(value, remap, function_name, span)?,
            order,
        },
        Rvalue::AtomicRmw {
            source,
            ty,
            pointer,
            op,
            value,
            order,
        } => Rvalue::AtomicRmw {
            source,
            ty,
            pointer: remap_operand(pointer, remap, function_name, span)?,
            op,
            value: remap_operand(value, remap, function_name, span)?,
            order,
        },
        Rvalue::AtomicCompareExchange {
            source,
            ty,
            pointer,
            expected,
            desired,
            success,
            failure,
        } => Rvalue::AtomicCompareExchange {
            source,
            ty,
            pointer: remap_operand(pointer, remap, function_name, span)?,
            expected: remap_operand(expected, remap, function_name, span)?,
            desired: remap_operand(desired, remap, function_name, span)?,
            success,
            failure,
        },
        _ => {
            return Err(named_function_error(
                function_name,
                span,
                "non-atomic rvalue reached atomic rvalue remapping",
            ));
        }
    })
}

fn remap_call_rvalue(
    value: Rvalue,
    remap: &[Option<LocalId>],
    function_name: &str,
) -> Result<Rvalue, MirOptimizationError> {
    let span = Some(rvalue_span(&value));
    Ok(match value {
        Rvalue::Call {
            source,
            ty,
            callee,
            abi,
            safepoint,
            args,
            params,
        } => Rvalue::Call {
            source,
            ty,
            callee,
            abi,
            safepoint,
            params,
            args: Box::new(
                args.into_iter()
                    .map(|arg| remap_operand(arg, remap, function_name, span))
                    .collect::<Result<Vec<_>, _>>()?
                    .into(),
            ),
        },
        Rvalue::CallPtr {
            source,
            ty,
            callee,
            params,
            return_type,
            args,
        } => Rvalue::CallPtr {
            source,
            ty,
            callee: remap_operand(callee, remap, function_name, span)?,
            params,
            return_type,
            args: Box::new(
                args.into_iter()
                    .map(|arg| remap_operand(arg, remap, function_name, span))
                    .collect::<Result<Vec<_>, _>>()?
                    .into(),
            ),
        },
        Rvalue::ProtocolCall {
            source,
            ty,
            object,
            method_index,
            params,
            args,
        } => Rvalue::ProtocolCall {
            source,
            ty,
            object: remap_operand(object, remap, function_name, span)?,
            method_index,
            params,
            args: Box::new(
                args.into_iter()
                    .map(|arg| remap_operand(arg, remap, function_name, span))
                    .collect::<Result<Vec<_>, _>>()?
                    .into(),
            ),
        },
        _ => {
            return Err(named_function_error(
                function_name,
                span,
                "non-call rvalue reached call rvalue remapping",
            ));
        }
    })
}

fn remap_operand(
    operand: Operand,
    remap: &[Option<LocalId>],
    function_name: &str,
    span: Option<Span>,
) -> Result<Operand, MirOptimizationError> {
    Ok(match operand {
        Operand::Const(_) => operand,
        Operand::Copy(place) => Operand::Copy(remap_place(place, remap, function_name, span)?),
    })
}

fn remap_place(
    place: Place,
    remap: &[Option<LocalId>],
    function_name: &str,
    span: Option<Span>,
) -> Result<Place, MirOptimizationError> {
    Ok(Place {
        local: remap_local(place.local, remap, function_name, span)?,
        projections: place
            .projections
            .into_iter()
            .map(|projection| {
                Ok(match projection {
                    Projection::Deref => Projection::Deref,
                    Projection::Field(index) => Projection::Field(index),
                    Projection::Index(PlaceIndex::Const(index)) => {
                        Projection::Index(PlaceIndex::Const(index))
                    }
                    Projection::Index(PlaceIndex::Local(local)) => Projection::Index(
                        PlaceIndex::Local(remap_local(local, remap, function_name, span)?),
                    ),
                })
            })
            .collect::<Result<_, MirOptimizationError>>()?,
    })
}

fn remap_local(
    local: LocalId,
    remap: &[Option<LocalId>],
    function_name: &str,
    span: Option<Span>,
) -> Result<LocalId, MirOptimizationError> {
    remap
        .get(local.0 as usize)
        .and_then(|local| *local)
        .ok_or_else(|| {
            named_function_error(
                function_name,
                span,
                format!("missing compacted local mapping for `{}`", local.0),
            )
        })
}
