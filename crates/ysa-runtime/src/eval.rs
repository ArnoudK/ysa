mod atomic;
mod casts;
mod gc_threads;
mod locals;
mod protocol;
mod value_types;

use atomic::eval_atomic_rvalue;
use casts::eval_cast;
pub(crate) use locals::{local_value, local_value_mut, set_local_value};
use protocol::{eval_protocol_call_rvalue, eval_protocol_object};
use value_types::{eval_string_pointer_index, runtime_effective_type};
use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlockId, CompareOp, Constant, FunctionId, FunctionLiveness, LocalId, MirFunction,
    MirModule, Operand, Rvalue, Statement, Terminator,
};
use ysa_sema::{AllocatorKind, Type};

use crate::{
    arithmetic::eval_binary,
    heap::{RuntimeLocals, RuntimeState},
    place::{
        AssignContext, address_of_place, assign_place, coerce_runtime_value, eval_place,
        statement_span,
    },
    types::{
        RuntimeAllocationId, RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeSlice,
        RuntimeValue,
    },
};

fn aggregate_shape<'a>(
    module: &'a MirModule,
    aggregate: &ysa_sema::AggregateType,
) -> Option<&'a ysa_mir::MirStruct> {
    module.structs.get_aggregate(aggregate)
}

/// Validates and executes the module's `main` procedure.
///
/// # Errors
///
/// Returns a source-located error for invalid MIR, a missing entry point, or a runtime trap.
pub fn run_main(module: &MirModule) -> Result<RuntimeValue, RuntimeError> {
    ysa_mir::validate_mir(module).map_err(|error| {
        RuntimeError::message(error.to_string(), error.source_path.clone(), error.span)
    })?;
    let (function_index, _) = module
        .functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == "main")
        .ok_or_else(|| {
            RuntimeError::message(
                "no `main` procedure found",
                module.source_path.clone(),
                None,
            )
        })?;

    let function_index = u32::try_from(function_index).map_err(|_| {
        RuntimeError::message(
            "runtime function index exceeds the supported u32 space",
            module.source_path.clone(),
            None,
        )
    })?;
    let liveness = module
        .functions
        .iter()
        .map(FunctionLiveness::analyze)
        .collect();
    let mut state = RuntimeState::new(liveness);
    execute_function(module, FunctionId(function_index), Vec::new(), &mut state)
}

fn execute_function(
    module: &MirModule,
    function_id: FunctionId,
    args: Vec<RuntimeValue>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let function = module.function(function_id).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime function `{function_id:?}` not found"),
            module.source_path.clone(),
            None,
        )
    })?;
    let locals = initialize_function_locals(module, function, args)?;
    let frame = state.push_frame(locals, function.gc_enabled, function_id)?;
    let mut current = BasicBlockId(0);

    let result = loop {
        let block = function.blocks.get(current.0 as usize).ok_or_else(|| {
            RuntimeError::message(
                format!("runtime basic block `{}` not found", current.0),
                module.source_path.clone(),
                None,
            )
        })?;
        for (statement_index, statement) in block.statements.iter().enumerate() {
            state.set_statement_liveness(frame, current.0 as usize, statement_index)?;
            match statement {
                Statement::Assign { target, value, .. } => {
                    let local = &function.locals[target.local.0 as usize];

                    let value = eval_rvalue(module, value, frame, Some(&local.ty), state)?;
                    assign_place(
                        module,
                        target,
                        value,
                        frame,
                        state,
                        AssignContext {
                            root_ty: local.ty.clone(),
                            source_path: module.source_path.clone(),
                            span: Some(statement_span(statement)),
                        },
                    )?;
                }
                Statement::Eval { value, .. } => {
                    let _ = eval_rvalue(module, value, frame, None, state)?;
                }
            }
        }

        state.set_terminator_liveness(frame, current.0 as usize)?;
        match &block.terminator {
            Terminator::Unreachable { source } => {
                break Err(RuntimeError::message(
                    "semantically unreachable match path reached at runtime",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            }
            Terminator::Return {
                value: Some(value),
                source,
            } => {
                let value = eval_operand(value, frame, state)?;
                let value = coerce_runtime_value(
                    value,
                    &function.return_type,
                    module.source_path.clone(),
                    source.map(|source| source.span),
                )?;
                break Ok(value);
            }
            Terminator::Return { value: None, .. } => break Ok(RuntimeValue::Unit),
            Terminator::Goto { target } => current = *target,
            Terminator::Switch {
                source,
                discr,
                arms,
                otherwise,
            } => {
                let discr = eval_operand(discr, frame, state)?;
                if let Some((_, target)) = arms
                    .iter()
                    .find(|(pattern, _)| runtime_value_matches_constant(&discr, pattern))
                {
                    current = *target;
                } else if let Some(target) = otherwise {
                    current = *target;
                } else {
                    break Err(RuntimeError::message(
                        "non-exhaustive match reached at runtime",
                        module.source_path.clone(),
                        Some(source.span),
                    ));
                }
            }
        }
    };
    if let Some(frame) = state.pop_frame(frame) {
        for allocation in frame.allocations {
            state.heap.free_allocation(allocation);
        }
    }
    result
}

fn initialize_function_locals(
    module: &MirModule,
    function: &MirFunction,
    args: Vec<RuntimeValue>,
) -> Result<RuntimeLocals, RuntimeError> {
    if function.locals.len() < args.len() {
        return Err(RuntimeError::message(
            format!(
                "runtime call passed {} args to function with {} locals",
                args.len(),
                function.locals.len()
            ),
            module.source_path.clone(),
            None,
        ));
    }
    let mut locals = vec![None; function.locals.len()];
    for (index, value) in args.into_iter().enumerate() {
        let local = &function.locals[index];
        let value = coerce_runtime_value(value, &local.ty, module.source_path.clone(), None)?;
        let local_id = u32::try_from(index).map_err(|_| {
            RuntimeError::message(
                "runtime local identifier exceeds the u32 identifier space",
                module.source_path.clone(),
                None,
            )
        })?;
        set_local_value(
            &mut locals,
            LocalId(local_id),
            value,
            module.source_path.clone(),
            None,
        )?;
    }
    Ok(locals)
}

fn eval_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Use { .. } | Rvalue::Binary { .. } | Rvalue::Compare { .. } => {
            eval_scalar_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::AtomicInit { .. }
        | Rvalue::AtomicLoad { .. }
        | Rvalue::AtomicStore { .. }
        | Rvalue::AtomicRmw { .. }
        | Rvalue::AtomicCompareExchange { .. } => eval_atomic_rvalue(module, value, frame, state),
        Rvalue::AggregateStruct { .. }
        | Rvalue::Variant { .. }
        | Rvalue::AddressOf { .. }
        | Rvalue::Cast { .. }
        | Rvalue::Not { .. } => eval_aggregate_rvalue(module, value, frame, expected_ty, state),
        Rvalue::GcEnable { .. } | Rvalue::InitGc { .. } | Rvalue::GcAllocator { .. } => {
            eval_gc_rvalue(module, value, frame, state)
        }
        Rvalue::Alloc { .. }
        | Rvalue::Collect { .. }
        | Rvalue::Realloc { .. }
        | Rvalue::Free { .. } => eval_allocation_rvalue(module, value, frame, expected_ty, state),
        Rvalue::MemCopy { .. } | Rvalue::MemSet { .. } => {
            eval_memory_rvalue(module, value, frame, state)
        }
        Rvalue::Call { .. } | Rvalue::CallPtr { .. } | Rvalue::ProtocolCall { .. } => {
            eval_call_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::Closure {
            function,
            environment,
            ..
        } => {
            let RuntimeValue::Pointer(environment) = eval_operand(environment, frame, state)?
            else {
                return Err(RuntimeError::message(
                    "closure environment did not evaluate to a pointer",
                    module.source_path.clone(),
                    Some(value.source().span),
                ));
            };
            Ok(RuntimeValue::Closure {
                function: *function,
                environment,
            })
        }
        Rvalue::ProtocolObject { .. } => eval_protocol_object(module, value, frame, state),
        Rvalue::GcSpawn { .. } => gc_threads::eval_gc_spawn(module, value),
        Rvalue::SliceIndex { .. } | Rvalue::SliceRange { .. } => {
            eval_slice_rvalue(module, value, frame, expected_ty, state)
        }
    }
}

fn invalid_rvalue_category(
    module: &MirModule,
    value: &Rvalue,
    category: &'static str,
) -> RuntimeError {
    RuntimeError::message(
        format!("invalid MIR: {category} evaluator received an incompatible rvalue"),
        module.source_path.clone(),
        Some(value.source().span),
    )
}

fn eval_scalar_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Use {
            operand,
            ty,
            source,
        } => {
            let value = eval_operand(operand, frame, state)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            coerce_runtime_value(
                value,
                effective_ty,
                module.source_path.clone(),
                Some(source.span),
            )
        }
        Rvalue::Binary {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => {
            let lhs = eval_operand(lhs, frame, state)?;
            let rhs = eval_operand(rhs, frame, state)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            eval_binary(module, source.span, effective_ty, *op, lhs, rhs)
        }
        Rvalue::Compare {
            source,
            ty,
            lhs,
            op,
            rhs,
        } => {
            let lhs = eval_operand(lhs, frame, state)?;
            let rhs = eval_operand(rhs, frame, state)?;
            eval_compare(module, source.span, ty, *op, lhs, rhs)
        }
        _ => Err(invalid_rvalue_category(module, value, "scalar")),
    }
}

fn eval_aggregate_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::AggregateStruct { .. } => {
            eval_aggregate_struct_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::Variant {
            source,
            ty,
            variant_index,
            payload,
        } => eval_variant_rvalue(
            module,
            source.span,
            runtime_effective_type(ty, expected_ty),
            *variant_index,
            payload.as_ref(),
            frame,
            state,
        ),
        Rvalue::AddressOf { source, place, .. } => Ok(RuntimeValue::Pointer(address_of_place(
            place,
            frame,
            state,
            module.source_path.clone(),
            Some(source.span),
        )?)),
        Rvalue::Cast {
            source,
            kind,
            ty,
            source_ty,
            value,
        } => {
            let value = eval_operand(value, frame, state)?;
            eval_cast(module, source.span, *kind, ty, source_ty, value)
        }
        Rvalue::Not { source, operand } => {
            let RuntimeValue::Bool(value) = eval_operand(operand, frame, state)? else {
                return Err(RuntimeError::message(
                    "runtime logical `not` requires a bool operand",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            };
            Ok(RuntimeValue::Bool(!value))
        }
        _ => Err(invalid_rvalue_category(module, value, "aggregate")),
    }
}

fn eval_aggregate_struct_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::AggregateStruct { source, ty, fields } = value else {
        return Err(invalid_rvalue_category(module, value, "aggregate struct"));
    };
    if let Type::FixedArray { element, len } = runtime_effective_type(ty, expected_ty) {
        if u64::try_from(fields.len()).ok() != Some(*len) {
            return Err(RuntimeError::message(
                format!(
                    "runtime fixed array element count mismatch: expected {}, got {}",
                    len,
                    fields.len()
                ),
                module.source_path.clone(),
                Some(source.span),
            ));
        }
        let mut values = Vec::with_capacity(fields.len());
        for operand in fields {
            let value = eval_operand(operand, frame, state)?;
            values.push(coerce_runtime_value(
                value,
                element,
                module.source_path.clone(),
                Some(source.span),
            )?);
        }
        return Ok(RuntimeValue::Struct(values));
    }

    let Type::Aggregate(aggregate) = runtime_effective_type(ty, expected_ty) else {
        return Err(RuntimeError::message(
            "runtime aggregate rvalue requires a struct type",
            module.source_path.clone(),
            Some(source.span),
        ));
    };
    let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime struct shape missing for `{}`", aggregate.name),
            module.source_path.clone(),
            Some(source.span),
        )
    })?;
    if shape.field_types.len() != fields.len() {
        return Err(RuntimeError::message(
            format!(
                "runtime aggregate field count mismatch for `{}`: expected {}, got {}",
                aggregate.name,
                shape.field_types.len(),
                fields.len()
            ),
            module.source_path.clone(),
            Some(source.span),
        ));
    }
    let mut values = Vec::with_capacity(fields.len());
    for (operand, field_ty) in fields.iter().zip(&shape.field_types) {
        let value = eval_operand(operand, frame, state)?;
        values.push(coerce_runtime_value(
            value,
            field_ty,
            module.source_path.clone(),
            Some(source.span),
        )?);
    }
    Ok(RuntimeValue::Struct(values))
}

fn eval_gc_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::GcEnable { .. } => {
            state.set_frame_gc_enabled(frame, true)?;
            Ok(RuntimeValue::Unit)
        }
        Rvalue::InitGc { .. } => {
            state.set_frame_gc_enabled(frame, true)?;
            Ok(RuntimeValue::Gc)
        }
        Rvalue::GcAllocator { gc, .. } => {
            let gc = eval_operand(gc, frame, state)?;
            match gc {
                RuntimeValue::Gc => Ok(RuntimeValue::Allocator(AllocatorKind::Gc)),
                _ => Err(RuntimeError::message(
                    "runtime `GC.allocator()` requires a GC value",
                    module.source_path.clone(),
                    None,
                )),
            }
        }
        _ => Err(invalid_rvalue_category(module, value, "GC")),
    }
}

fn eval_allocation_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Alloc {
            source,
            allocator_value,
            ty,
            element_ty,
            count,
        } => {
            let allocator_value = eval_operand(allocator_value, frame, state)?;
            let count = eval_operand(count, frame, state)?;
            eval_alloc(
                module,
                RuntimeAllocRequest {
                    span: source.span,
                    allocator_value: &allocator_value,
                    result_ty: runtime_effective_type(ty, expected_ty),
                    element_ty,
                    count: &count,
                    frame,
                },
                state,
            )
        }
        Rvalue::Collect { source, gc } => {
            let gc = eval_operand(gc, frame, state)?;
            eval_collect(module, source.span, &gc, state)
        }
        Rvalue::Realloc {
            source,
            allocator_value,
            ty,
            value,
            count,
        } => {
            let allocator_value = eval_operand(allocator_value, frame, state)?;
            let value = eval_operand(value, frame, state)?;
            let count = eval_operand(count, frame, state)?;
            eval_realloc(
                module,
                source.span,
                &allocator_value,
                runtime_effective_type(ty, expected_ty),
                value,
                &count,
                state,
            )
        }
        Rvalue::Free {
            source,
            allocator_value,
            value,
        } => {
            let allocator_value = eval_operand(allocator_value, frame, state)?;
            let value = eval_operand(value, frame, state)?;
            eval_free(module, source.span, &allocator_value, &value, state)
        }
        _ => Err(invalid_rvalue_category(module, value, "allocation")),
    }
}

fn eval_memory_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::MemCopy {
            source,
            dst,
            src,
            count,
        } => {
            let dst = eval_operand(dst, frame, state)?;
            let src = eval_operand(src, frame, state)?;
            let count = count
                .as_ref()
                .map(|count| eval_operand(count, frame, state))
                .transpose()?;
            eval_mem_copy(module, source.span, dst, src, count, state)
        }
        Rvalue::MemSet { source, dst, value } => {
            let dst = eval_operand(dst, frame, state)?;
            let value = eval_operand(value, frame, state)?;
            eval_mem_set(module, source.span, dst, &value, state)
        }
        _ => Err(invalid_rvalue_category(module, value, "memory")),
    }
}

fn eval_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Call { .. } => eval_direct_call_rvalue(module, value, frame, expected_ty, state),
        Rvalue::CallPtr { .. } => {
            eval_indirect_call_rvalue(module, value, frame, expected_ty, state)
        }
        Rvalue::ProtocolCall { .. } => {
            eval_protocol_call_rvalue(module, value, frame, expected_ty, state)
        }
        _ => Err(invalid_rvalue_category(module, value, "call")),
    }
}

fn eval_direct_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::Call {
        source,
        ty,
        callee,
        args,
        ..
    } = value
    else {
        return Err(invalid_rvalue_category(module, value, "direct call"));
    };
    let function_id = match callee {
        ysa_mir::CallTarget::Function(id) => *id,
        ysa_mir::CallTarget::Extern(symbol) => {
            return Err(RuntimeError::message(
                format!("runtime cannot execute extern function `{symbol}`"),
                module.source_path.clone(),
                Some(source.span),
            ));
        }
    };
    let function = module.function(function_id).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime function `{callee:?}` not found"),
            module.source_path.clone(),
            Some(source.span),
        )
    })?;
    let mut values = Vec::with_capacity(args.len());
    for (index, operand) in args.iter().enumerate() {
        let value = eval_operand(operand, frame, state)?;
        let param_ty = function
            .locals
            .get(index)
            .map(|local| &local.ty)
            .ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "runtime parameter {} missing for `{}`",
                        index, function.name
                    ),
                    module.source_path.clone(),
                    Some(source.span),
                )
            })?;
        values.push(coerce_runtime_value(
            value,
            param_ty,
            module.source_path.clone(),
            Some(source.span),
        )?);
    }
    let value = execute_function(module, function_id, values, state)?;
    let effective_ty = runtime_effective_type(ty, expected_ty);
    coerce_runtime_value(
        value,
        effective_ty,
        module.source_path.clone(),
        Some(source.span),
    )
}

fn eval_indirect_call_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Rvalue::CallPtr {
        source,
        ty,
        callee,
        args,
        ..
    } = value
    else {
        return Err(invalid_rvalue_category(module, value, "indirect call"));
    };
    let (callee, environment) = match eval_operand(callee, frame, state)? {
        RuntimeValue::ProcRef(callee) => (callee, None),
        RuntimeValue::Closure {
            function,
            environment,
        } => (function, Some(environment)),
        _ => {
            return Err(RuntimeError::message(
                "runtime indirect call callee is not a proc",
                module.source_path.clone(),
                Some(source.span),
            ));
        }
    };
    let function = module.function(callee).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime function `{callee:?}` not found"),
            module.source_path.clone(),
            Some(source.span),
        )
    })?;
    let environment_offset = usize::from(environment.is_some());
    let mut values = Vec::with_capacity(args.len() + environment_offset);
    if let Some(environment) = environment {
        values.push(RuntimeValue::Pointer(environment));
    }
    for (index, operand) in args.iter().enumerate() {
        let value = eval_operand(operand, frame, state)?;
        let param_ty = function
            .locals
            .get(index + environment_offset)
            .map(|local| &local.ty)
            .ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "runtime parameter {} missing for `{}`",
                        index, function.name
                    ),
                    module.source_path.clone(),
                    Some(source.span),
                )
            })?;
        values.push(coerce_runtime_value(
            value,
            param_ty,
            module.source_path.clone(),
            Some(source.span),
        )?);
    }
    let value = execute_function(module, callee, values, state)?;
    let effective_ty = runtime_effective_type(ty, expected_ty);
    coerce_runtime_value(
        value,
        effective_ty,
        module.source_path.clone(),
        Some(source.span),
    )
}

fn eval_slice_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::SliceIndex {
            source,
            element_ty,
            slice,
            index,
        } => {
            let slice = eval_operand(slice, frame, state)?;
            let index = eval_operand(index, frame, state)?;
            eval_slice_index(
                module,
                source.span,
                element_ty,
                slice,
                &index,
                expected_ty,
                state,
            )
        }
        Rvalue::SliceRange {
            source,
            slice,
            start,
            end,
            ..
        } => {
            let slice = eval_operand(slice, frame, state)?;
            let start = eval_operand(start, frame, state)?;
            let end = end
                .as_ref()
                .map(|end| eval_operand(end, frame, state))
                .transpose()?;
            eval_slice_range(module, source.span, slice, &start, end.as_ref())
        }
        _ => Err(invalid_rvalue_category(module, value, "slice")),
    }
}

fn runtime_usize(
    module: &MirModule,
    span: Span,
    value: &RuntimeValue,
    integer_message: &'static str,
    negative_message: &'static str,
) -> Result<usize, RuntimeError> {
    let RuntimeValue::Int(value) = value else {
        return Err(RuntimeError::message(
            integer_message,
            module.source_path.clone(),
            Some(span),
        ));
    };
    usize::try_from(*value).map_err(|_| {
        RuntimeError::message(negative_message, module.source_path.clone(), Some(span))
    })
}

fn require_slice_value(
    module: &MirModule,
    span: Span,
    value: RuntimeValue,
    message: &'static str,
) -> Result<RuntimeSlice, RuntimeError> {
    let RuntimeValue::Slice(slice) = value else {
        return Err(RuntimeError::message(
            message,
            module.source_path.clone(),
            Some(span),
        ));
    };
    Ok(slice)
}

fn require_slice_allocation(
    module: &MirModule,
    span: Span,
    slice: &RuntimeSlice,
    message: &'static str,
) -> Result<RuntimeAllocationId, RuntimeError> {
    slice
        .allocation
        .ok_or_else(|| RuntimeError::message(message, module.source_path.clone(), Some(span)))
}

pub(crate) fn eval_operand(
    operand: &Operand,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match operand {
        Operand::Const(Constant::Int(value)) => Ok(RuntimeValue::Int(*value)),
        Operand::Const(Constant::F32(value)) => Ok(RuntimeValue::F32(*value)),
        Operand::Const(Constant::F64(value)) => Ok(RuntimeValue::F64(*value)),
        Operand::Const(Constant::Bool(value)) => Ok(RuntimeValue::Bool(*value)),
        Operand::Const(Constant::String(value)) => Ok(RuntimeValue::String(value.clone())),
        Operand::Const(Constant::Allocator(value)) => Ok(RuntimeValue::Allocator(*value)),
        Operand::Const(Constant::Null(_)) => Ok(RuntimeValue::Null),
        Operand::Const(Constant::ProcRef { function, .. }) => Ok(RuntimeValue::ProcRef(*function)),
        Operand::Copy(place) => eval_place(place, frame, state),
    }
}

fn runtime_value_matches_constant(value: &RuntimeValue, constant: &Constant) -> bool {
    match (value, constant) {
        (RuntimeValue::Int(lhs), Constant::Int(rhs)) => *lhs == *rhs,
        (RuntimeValue::F32(lhs), Constant::F32(rhs)) => *lhs == *rhs,
        (RuntimeValue::F64(lhs), Constant::F64(rhs)) => *lhs == *rhs,
        (RuntimeValue::Bool(lhs), Constant::Bool(rhs)) => *lhs == *rhs,
        (RuntimeValue::String(lhs), Constant::String(rhs)) => lhs == rhs,
        (RuntimeValue::Allocator(lhs), Constant::Allocator(rhs)) => lhs == rhs,
        (RuntimeValue::Null, Constant::Null(_)) => true,
        (RuntimeValue::ProcRef(lhs), Constant::ProcRef { function, .. }) => lhs == function,
        _ => false,
    }
}

#[expect(
    clippy::float_cmp,
    reason = "runtime floating-point equality implements YSA's exact IEEE equality semantics"
)]
fn eval_compare(
    module: &MirModule,
    span: Span,
    ty: &Type,
    op: CompareOp,
    lhs: RuntimeValue,
    rhs: RuntimeValue,
) -> Result<RuntimeValue, RuntimeError> {
    let result = match (ty, lhs, rhs) {
        (Type::Bool, RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => match op {
            CompareOp::Eq => lhs == rhs,
            other => {
                return Err(RuntimeError::message(
                    format!("runtime boolean comparison `{other:?}` is not implemented"),
                    module.source_path.clone(),
                    Some(span),
                ));
            }
        },
        (
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::ConstInt,
            RuntimeValue::Int(lhs),
            RuntimeValue::Int(rhs),
        ) => match op {
            CompareOp::Lt => lhs < rhs,
            CompareOp::Le => lhs <= rhs,
            CompareOp::Eq => lhs == rhs,
            CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                return Err(RuntimeError::message(
                    "runtime float comparison op received integer operands",
                    module.source_path.clone(),
                    Some(span),
                ));
            }
        },
        (
            Type::U8 | Type::U16 | Type::U32 | Type::U64,
            RuntimeValue::Int(lhs),
            RuntimeValue::Int(rhs),
        ) => eval_unsigned_compare(module, span, op, lhs, rhs)?,
        (Type::Flags { .. }, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs))
            if matches!(op, CompareOp::Eq) =>
        {
            lhs == rhs
        }
        (Type::F32, RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
            let lhs = f32::from_bits(lhs);
            let rhs = f32::from_bits(rhs);
            match op {
                CompareOp::FloatLt => lhs < rhs,
                CompareOp::FloatLe => lhs <= rhs,
                CompareOp::FloatEq => lhs == rhs,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    return Err(RuntimeError::message(
                        "runtime plain comparison op received float operands",
                        module.source_path.clone(),
                        Some(span),
                    ));
                }
            }
        }
        (Type::F64, RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
            let lhs = f64::from_bits(lhs);
            let rhs = f64::from_bits(rhs);
            match op {
                CompareOp::FloatLt => lhs < rhs,
                CompareOp::FloatLe => lhs <= rhs,
                CompareOp::FloatEq => lhs == rhs,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    return Err(RuntimeError::message(
                        "runtime plain comparison op received float operands",
                        module.source_path.clone(),
                        Some(span),
                    ));
                }
            }
        }
        _ => {
            return Err(RuntimeError::message(
                format!(
                    "runtime comparison for `{}` is not implemented yet",
                    display_type(ty)
                ),
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    Ok(RuntimeValue::Bool(result))
}

fn eval_unsigned_compare(
    module: &MirModule,
    span: Span,
    op: CompareOp,
    lhs: i64,
    rhs: i64,
) -> Result<bool, RuntimeError> {
    let negative = || {
        RuntimeError::message(
            "runtime unsigned comparison received a negative value",
            module.source_path.clone(),
            Some(span),
        )
    };
    let lhs = u64::try_from(lhs).map_err(|_| negative())?;
    let rhs = u64::try_from(rhs).map_err(|_| negative())?;
    match op {
        CompareOp::Lt => Ok(lhs < rhs),
        CompareOp::Le => Ok(lhs <= rhs),
        CompareOp::Eq => Ok(lhs == rhs),
        CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => Err(RuntimeError::message(
            "runtime float comparison op received integer operands",
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn eval_slice_index(
    module: &MirModule,
    span: Span,
    element_ty: &Type,
    slice: RuntimeValue,
    index: &RuntimeValue,
    expected_ty: Option<&Type>,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let index = runtime_usize(
        module,
        span,
        index,
        "runtime indexing requires an integer index",
        "runtime index must be non-negative",
    )?;

    let value = match slice {
        RuntimeValue::Slice(slice) => {
            if index >= slice.len {
                return Err(RuntimeError::message(
                    "runtime slice index out of bounds",
                    module.source_path.clone(),
                    Some(span),
                ));
            }
            let allocation = slice.allocation.ok_or_else(|| {
                RuntimeError::message(
                    "runtime slice has no backing allocation",
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            state
                .heap
                .allocation(allocation)
                .and_then(|allocation| allocation.elements.get(slice.offset + index))
                .cloned()
                .ok_or_else(|| {
                    RuntimeError::message(
                        "runtime slice index out of bounds",
                        module.source_path.clone(),
                        Some(span),
                    )
                })?
        }
        RuntimeValue::Pointer(RuntimePointer::Heap {
            allocation,
            element_index,
            projections,
        }) if projections.is_empty() => state
            .heap
            .allocation(allocation)
            .and_then(|allocation| allocation.elements.get(element_index + index))
            .cloned()
            .ok_or_else(|| {
                RuntimeError::message(
                    "runtime unknown-length array index out of bounds",
                    module.source_path.clone(),
                    Some(span),
                )
            })?,
        RuntimeValue::Pointer(RuntimePointer::Dangling) => {
            return Err(RuntimeError::message(
                "runtime indexing on dangling unknown-length array",
                module.source_path.clone(),
                Some(span),
            ));
        }
        RuntimeValue::Pointer(RuntimePointer::String { bytes, byte_index }) => {
            eval_string_pointer_index(module, span, &bytes, byte_index, index)?
        }
        RuntimeValue::Pointer(RuntimePointer::Frame { .. } | RuntimePointer::Heap { .. }) => {
            return Err(RuntimeError::message(
                "runtime unknown-length array indexing requires a flat heap pointer",
                module.source_path.clone(),
                Some(span),
            ));
        }
        RuntimeValue::Struct(values) => values.get(index).cloned().ok_or_else(|| {
            RuntimeError::message(
                "runtime fixed array index out of bounds",
                module.source_path.clone(),
                Some(span),
            )
        })?,
        _ => {
            return Err(RuntimeError::message(
                "runtime indexing requires a slice or unknown-length array value",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };

    coerce_runtime_value(
        value,
        runtime_effective_type(element_ty, expected_ty),
        module.source_path.clone(),
        Some(span),
    )
}

fn eval_slice_range(
    module: &MirModule,
    span: Span,
    slice: RuntimeValue,
    start: &RuntimeValue,
    end: Option<&RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    let slice = require_slice_value(
        module,
        span,
        slice,
        "runtime slice range requires a slice value",
    )?;
    let start = runtime_usize(
        module,
        span,
        start,
        "runtime slice range start requires an integer value",
        "runtime slice range start must be non-negative",
    )?;
    let end = match end {
        Some(end) => runtime_usize(
            module,
            span,
            end,
            "runtime slice range end requires an integer value",
            "runtime slice range end must be non-negative",
        )?,
        None => slice.len,
    };
    if start > end || end > slice.len {
        return Err(RuntimeError::message(
            "runtime slice range out of bounds",
            module.source_path.clone(),
            Some(span),
        ));
    }
    Ok(RuntimeValue::Slice(RuntimeSlice {
        allocation: slice.allocation,
        offset: slice.offset + start,
        len: end - start,
    }))
}

#[derive(Clone, Copy)]
struct RuntimeAllocRequest<'a> {
    span: Span,
    allocator_value: &'a RuntimeValue,
    result_ty: &'a Type,
    element_ty: &'a Type,
    count: &'a RuntimeValue,
    frame: RuntimeFrameId,
}

fn eval_alloc(
    module: &MirModule,
    request: RuntimeAllocRequest<'_>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeAllocRequest {
        span,
        allocator_value,
        result_ty,
        element_ty,
        count,
        frame,
    } = request;
    let allocator = require_allocator_value(module, span, allocator_value)?;
    require_allocator_result_type(module, span, allocator, result_ty)?;
    let count = runtime_usize(
        module,
        span,
        count,
        "runtime allocation requires an integer count",
        "runtime allocation count must be non-negative",
    )?;
    if matches!(allocator, AllocatorKind::Gc) && !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "GC allocation requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let mut elements = Vec::with_capacity(count);
    for _ in 0..count {
        elements.push(default_runtime_value_for_type(module, element_ty)?);
    }
    let allocation = state.heap.allocate(allocator, elements).ok_or_else(|| {
        RuntimeError::message(
            "runtime heap allocation identifier space exhausted",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    if matches!(allocator, AllocatorKind::Stack) {
        state.record_frame_allocation(frame, allocation)?;
    }
    match result_ty {
        Type::Pointer { .. } => Ok(RuntimeValue::Pointer(RuntimePointer::Heap {
            allocation,
            element_index: 0,
            projections: Vec::new(),
        })),
        Type::Slice { .. } => Ok(RuntimeValue::Slice(RuntimeSlice {
            allocation: Some(allocation),
            offset: 0,
            len: count,
        })),
        _ => Err(RuntimeError::message(
            format!(
                "runtime allocation requires pointer or slice result, got `{}`",
                display_type(result_ty)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn eval_collect(
    module: &MirModule,
    span: Span,
    gc: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    if !matches!(gc, RuntimeValue::Gc) {
        return Err(RuntimeError::message(
            "@collect expects a GC value",
            module.source_path.clone(),
            Some(span),
        ));
    }
    if !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "GC collection requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let collected = state.collect_garbage();
    let collected = i64::try_from(collected).map_err(|_| {
        RuntimeError::message(
            "runtime GC collected allocation count does not fit in i64",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    Ok(RuntimeValue::Int(collected))
}

fn eval_realloc(
    module: &MirModule,
    span: Span,
    allocator_value: &RuntimeValue,
    result_ty: &Type,
    value: RuntimeValue,
    count: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    require_allocator_result_type(module, span, allocator, result_ty)?;
    if matches!(allocator, AllocatorKind::Arena | AllocatorKind::Stack) {
        return Err(RuntimeError::message(
            format!(
                "allocator.realloc does not support `{}`",
                allocator.display()
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let new_len = runtime_usize(
        module,
        span,
        count,
        "runtime reallocation requires an integer count",
        "runtime reallocation count must be non-negative",
    )?;
    if matches!(allocator, AllocatorKind::Gc) && !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "GC reallocation requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let slice = require_slice_value(
        module,
        span,
        value,
        "allocator.realloc expects a slice value",
    )?;
    let old_allocation = require_slice_allocation(
        module,
        span,
        &slice,
        "allocator.realloc expects a heap-backed slice",
    )?;
    let old_elements = state.heap.clone_elements_for_realloc(
        old_allocation,
        allocator,
        module.source_path.clone(),
        span,
    )?;
    let mut new_elements = Vec::with_capacity(new_len);
    let preserved_len = slice.len.min(new_len);
    for element in old_elements
        .into_iter()
        .skip(slice.offset)
        .take(preserved_len)
    {
        new_elements.push(element);
    }
    let element_ty = match result_ty {
        Type::Slice { element, .. } => element.as_ref(),
        _ => {
            return Err(RuntimeError::message(
                "allocator.realloc requires a slice result type",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };
    for _ in preserved_len..new_len {
        new_elements.push(default_runtime_value_for_type(module, element_ty)?);
    }
    let allocation = state
        .heap
        .allocate(allocator, new_elements)
        .ok_or_else(|| {
            RuntimeError::message(
                "runtime heap allocation identifier space exhausted during reallocation",
                module.source_path.clone(),
                Some(span),
            )
        })?;
    if matches!(allocator, AllocatorKind::C) {
        state
            .heap
            .free_c_allocation(old_allocation, module.source_path.clone(), span)?;
    }
    Ok(RuntimeValue::Slice(RuntimeSlice {
        allocation: Some(allocation),
        offset: 0,
        len: new_len,
    }))
}

fn eval_free(
    module: &MirModule,
    span: Span,
    allocator_value: &RuntimeValue,
    value: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    if !matches!(allocator, AllocatorKind::C) {
        return Err(RuntimeError::message(
            format!(
                "allocator.free only supports `{}`",
                AllocatorKind::C.display()
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let allocation = match value {
        RuntimeValue::Pointer(RuntimePointer::Heap { allocation, .. })
        | RuntimeValue::Slice(RuntimeSlice {
            allocation: Some(allocation),
            ..
        }) => *allocation,
        RuntimeValue::Pointer(RuntimePointer::Dangling | RuntimePointer::Frame { .. })
        | RuntimeValue::Slice(RuntimeSlice {
            allocation: None, ..
        }) => {
            return Err(RuntimeError::message(
                "allocator.free expects a heap-backed pointer or slice",
                module.source_path.clone(),
                Some(span),
            ));
        }
        _ => {
            return Err(RuntimeError::message(
                "allocator.free expects a pointer or slice value",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };
    state
        .heap
        .free_c_allocation(allocation, module.source_path.clone(), span)?;
    Ok(RuntimeValue::Unit)
}

fn eval_mem_copy(
    module: &MirModule,
    span: Span,
    dst: RuntimeValue,
    src: RuntimeValue,
    count: Option<RuntimeValue>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let dst = require_slice_value(module, span, dst, "@memCopy destination must be a slice")?;
    let src = require_slice_value(module, span, src, "@memCopy source must be a slice")?;
    let count = match count {
        Some(count) => runtime_usize(
            module,
            span,
            &count,
            "@memCopyN count must be an integer",
            "@memCopyN count must be non-negative",
        )?,
        None => src.len,
    };
    if src.len < count {
        return Err(RuntimeError::message(
            format!(
                "@memCopy source is too short for {} elements, got {}",
                count, src.len
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    if dst.len < count {
        return Err(RuntimeError::message(
            format!(
                "@memCopy destination is too short for {} elements, got {}",
                count, dst.len
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let dst_allocation = require_slice_allocation(
        module,
        span,
        &dst,
        "@memCopy destination must have a backing allocation",
    )?;
    let src_allocation = require_slice_allocation(
        module,
        span,
        &src,
        "@memCopy source must have a backing allocation",
    )?;
    if dst_allocation == src_allocation && count != 0 {
        return Err(RuntimeError::message(
            "@memCopy does not allow overlapping slices; use @memMove when overlap is intended",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let copied = state
        .heap
        .allocation(src_allocation)
        .ok_or_else(|| {
            RuntimeError::message(
                "@memCopy source allocation was not found",
                module.source_path.clone(),
                Some(span),
            )
        })?
        .elements
        .get(src.offset..src.offset + count)
        .ok_or_else(|| {
            RuntimeError::message(
                "@memCopy source slice is out of bounds",
                module.source_path.clone(),
                Some(span),
            )
        })?
        .to_vec();
    let dst_record = state.heap.allocation_mut(dst_allocation).ok_or_else(|| {
        RuntimeError::message(
            "@memCopy destination allocation was not found",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let Some(dst_elements) = dst_record.elements.get_mut(dst.offset..dst.offset + count) else {
        return Err(RuntimeError::message(
            "@memCopy destination slice is out of bounds",
            module.source_path.clone(),
            Some(span),
        ));
    };
    dst_elements.clone_from_slice(&copied);
    Ok(RuntimeValue::Unit)
}

fn eval_mem_set(
    module: &MirModule,
    span: Span,
    dst: RuntimeValue,
    value: &RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let dst = require_slice_value(module, span, dst, "@memSet destination must be a slice")?;
    let dst_allocation = require_slice_allocation(
        module,
        span,
        &dst,
        "@memSet destination must have a backing allocation",
    )?;
    let dst_record = state.heap.allocation_mut(dst_allocation).ok_or_else(|| {
        RuntimeError::message(
            "@memSet destination allocation was not found",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let Some(dst_elements) = dst_record
        .elements
        .get_mut(dst.offset..dst.offset + dst.len)
    else {
        return Err(RuntimeError::message(
            "@memSet destination slice is out of bounds",
            module.source_path.clone(),
            Some(span),
        ));
    };
    for element in dst_elements {
        *element = value.clone();
    }
    Ok(RuntimeValue::Unit)
}

fn require_allocator_value(
    module: &MirModule,
    span: Span,
    allocator_value: &RuntimeValue,
) -> Result<AllocatorKind, RuntimeError> {
    let RuntimeValue::Allocator(actual) = allocator_value else {
        return Err(RuntimeError::message(
            "runtime allocation requires an allocator value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    Ok(*actual)
}

fn require_allocator_result_type(
    module: &MirModule,
    span: Span,
    allocator: AllocatorKind,
    result_ty: &Type,
) -> Result<(), RuntimeError> {
    let result_gc_managed = match result_ty {
        Type::Pointer { gc_managed, .. } | Type::Slice { gc_managed, .. } => *gc_managed,
        _ => return Ok(()),
    };
    if result_gc_managed != matches!(allocator, AllocatorKind::Gc) {
        return Err(RuntimeError::message(
            format!(
                "allocator `{}` cannot produce result type `{}`",
                allocator.display(),
                display_type(result_ty)
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    Ok(())
}

pub(crate) fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
        Type::Allocator => "Allocator",
        Type::Gc => "GC",
        Type::Abi => "Abi",
        Type::Target => "Target",
        Type::TargetKind => "TargetKind",
        Type::TargetArch => "TargetArch",
        Type::TargetOs => "TargetOs",
        Type::Link => "Link",
        Type::LinkSet => "LinkSet",
        Type::MemoryOrder => "MemoryOrder",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice { .. } => "slice",
        Type::UnknownArray { .. } => "unknown-length array",
        Type::FixedArray { .. } => "fixed array",
        Type::Option(_) => "option",
        Type::ErrorUnion { .. } => "error union",
        Type::Atomic(_) => "atomic",
        Type::Pointer { .. } => "pointer",
        Type::Proc { .. } => "proc",
        Type::DynamicProtocol(_) => "dynamic protocol",
        Type::Aggregate(_) => "struct",
        Type::Flags { .. } => "flags",
        Type::Module(_) => "module",
        Type::ConstInt => "untyped int",
        Type::ConstFloat => "untyped float",
        Type::Unit => "unit",
        Type::Unknown => "_",
    }
}

fn eval_variant_rvalue(
    module: &MirModule,
    span: Span,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Aggregate(aggregate) => eval_tag_variant_rvalue(
            module,
            span,
            aggregate,
            variant_index,
            payload,
            frame,
            state,
        ),
        Type::Option(inner) => match (variant_index, payload) {
            (0, None) => Ok(RuntimeValue::Option(None)),
            (1, Some(payload)) => Ok(RuntimeValue::Option(Some(Box::new(coerce_runtime_value(
                eval_operand(payload, frame, state)?,
                inner,
                module.source_path.clone(),
                Some(span),
            )?)))),
            (0, Some(_)) => Err(RuntimeError::message(
                "runtime none variant cannot carry a payload",
                module.source_path.clone(),
                Some(span),
            )),
            (1, None) => Err(RuntimeError::message(
                "runtime some variant requires a payload",
                module.source_path.clone(),
                Some(span),
            )),
            _ => Err(RuntimeError::message(
                "runtime option variant index out of bounds",
                module.source_path.clone(),
                Some(span),
            )),
        },
        Type::ErrorUnion { error, payload: ok } => {
            let mut values = Vec::with_capacity(3);
            values.push(RuntimeValue::Bool(variant_index != 0));
            values.push(default_runtime_value_for_type(module, error)?);
            values.push(default_runtime_value_for_type(module, ok)?);
            match (variant_index, payload) {
                (0, Some(payload)) => {
                    values[1] = coerce_runtime_value(
                        eval_operand(payload, frame, state)?,
                        error,
                        module.source_path.clone(),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (1, Some(payload)) => {
                    values[2] = coerce_runtime_value(
                        eval_operand(payload, frame, state)?,
                        ok,
                        module.source_path.clone(),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (1, None) if ok.as_ref() == &Type::Unit => Ok(RuntimeValue::Struct(values)),
                (0 | 1, None) => Err(RuntimeError::message(
                    "runtime error union variant requires a payload",
                    module.source_path.clone(),
                    Some(span),
                )),
                _ => Err(RuntimeError::message(
                    "runtime error union variant index out of bounds",
                    module.source_path.clone(),
                    Some(span),
                )),
            }
        }
        _ => Err(RuntimeError::message(
            format!(
                "runtime variant rvalue requires a variant type, got `{}`",
                display_type(ty)
            ),
            module.source_path.clone(),
            Some(span),
        )),
    }
}

fn eval_tag_variant_rvalue(
    module: &MirModule,
    span: Span,
    aggregate: &ysa_sema::AggregateType,
    variant_index: u32,
    payload: Option<&Operand>,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
        RuntimeError::message(
            format!("runtime aggregate shape missing for `{}`", aggregate.name),
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let payload_slot = 1 + (variant_index as usize);
    let payload_ty = shape.field_types.get(payload_slot).ok_or_else(|| {
        RuntimeError::message(
            format!(
                "runtime tag payload slot out of bounds for `{}`",
                aggregate.name
            ),
            module.source_path.clone(),
            Some(span),
        )
    })?;
    let mut values = Vec::with_capacity(shape.field_types.len());
    values.push(RuntimeValue::Int(i64::from(variant_index)));
    for field_ty in shape.field_types.iter().skip(1) {
        values.push(default_runtime_value_for_type(module, field_ty)?);
    }
    if let Some(payload) = payload {
        values[payload_slot] = coerce_runtime_value(
            eval_operand(payload, frame, state)?,
            payload_ty,
            module.source_path.clone(),
            Some(span),
        )?;
    }
    Ok(RuntimeValue::Struct(values))
}

fn default_runtime_value_for_type(
    module: &MirModule,
    ty: &Type,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Bool => Ok(RuntimeValue::Bool(false)),
        Type::F32 => Ok(RuntimeValue::F32(0.0f32.to_bits())),
        Type::F64 => Ok(RuntimeValue::F64(0.0f64.to_bits())),
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::Flags { .. }
        | Type::ConstInt => Ok(RuntimeValue::Int(0)),
        Type::String => Ok(RuntimeValue::String(String::new())),
        Type::Allocator => Ok(RuntimeValue::Allocator(AllocatorKind::C)),
        Type::Gc => Ok(RuntimeValue::Gc),
        Type::Slice { .. } => Ok(RuntimeValue::Slice(RuntimeSlice {
            allocation: None,
            offset: 0,
            len: 0,
        })),
        Type::Pointer { .. } | Type::UnknownArray { .. } => {
            Ok(RuntimeValue::Pointer(RuntimePointer::Dangling))
        }
        Type::FixedArray { element, len } => {
            let capacity = usize::try_from(*len).map_err(|_| {
                RuntimeError::message(
                    "runtime fixed-array length does not fit the host address space",
                    module.source_path.clone(),
                    None,
                )
            })?;
            let mut values = Vec::with_capacity(capacity);
            for _ in 0..*len {
                values.push(default_runtime_value_for_type(module, element)?);
            }
            Ok(RuntimeValue::Struct(values))
        }
        Type::Aggregate(aggregate) => {
            let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
                RuntimeError::message(
                    format!("runtime aggregate shape missing for `{}`", aggregate.name),
                    module.source_path.clone(),
                    None,
                )
            })?;
            let mut fields = Vec::with_capacity(shape.field_types.len());
            for field_ty in &shape.field_types {
                fields.push(default_runtime_value_for_type(module, field_ty)?);
            }
            Ok(RuntimeValue::Struct(fields))
        }
        Type::Option(_) => Ok(RuntimeValue::Option(None)),
        Type::ErrorUnion { error, payload } => Ok(RuntimeValue::Struct(vec![
            RuntimeValue::Bool(false),
            default_runtime_value_for_type(module, error)?,
            default_runtime_value_for_type(module, payload)?,
        ])),
        Type::Atomic(inner) => default_runtime_value_for_type(module, inner),
        Type::Unit => Ok(RuntimeValue::Unit),
        Type::Type
        | Type::Abi
        | Type::Target
        | Type::TargetKind
        | Type::TargetArch
        | Type::TargetOs
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
        | Type::Proc { .. }
        | Type::DynamicProtocol(_)
        | Type::Module(_)
        | Type::Unknown
        | Type::ConstFloat => Err(RuntimeError::message(
            format!(
                "runtime default value for `{}` is not implemented",
                display_type(ty)
            ),
            module.source_path.clone(),
            None,
        )),
    }
}
