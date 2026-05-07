use std::collections::{HashMap, HashSet};

use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlockId, CompareOp, Constant, LocalId, MirFunction, MirModule, Operand, Rvalue, Statement,
    Terminator,
};
use ysa_sema::{AllocatorKind, Type};

use crate::{
    arithmetic::eval_binary,
    place::{assign_place, coerce_runtime_value, eval_place, statement_span},
    types::{RuntimeAllocationId, RuntimeError, RuntimePointer, RuntimeSlice, RuntimeValue},
};

#[derive(Default)]
pub(crate) struct RuntimeState {
    heap: RuntimeHeap,
    frames: Vec<HashMap<LocalId, RuntimeValue>>,
    frame_allocations: Vec<Vec<RuntimeAllocationId>>,
    gc_enabled_frames: Vec<bool>,
}

#[derive(Default)]
pub(crate) struct RuntimeHeap {
    pub(crate) next_id: u64,
    pub(crate) allocations: HashMap<RuntimeAllocationId, RuntimeAllocation>,
}

pub(crate) struct RuntimeAllocation {
    pub(crate) allocator: AllocatorKind,
    pub(crate) elements: Vec<RuntimeValue>,
}

fn aggregate_key(aggregate: &ysa_sema::AggregateType) -> (ysa_sema::ModuleKey, ysa_sema::DeclId) {
    (
        aggregate.module_key.clone().unwrap_or_else(|| {
            panic!(
                "TODO: runtime aggregate `{}` missing module identity",
                aggregate.name
            )
        }),
        aggregate.decl_id,
    )
}

fn aggregate_shape<'a>(
    module: &'a MirModule,
    aggregate: &ysa_sema::AggregateType,
) -> Option<&'a ysa_mir::MirStruct> {
    module.structs.get(&aggregate_key(aggregate))
}

pub fn run_main(module: &MirModule) -> Result<RuntimeValue, RuntimeError> {
    let function = module
        .functions
        .iter()
        .find(|function| function.name == "main")
        .ok_or_else(|| {
            RuntimeError::message(
                "no `main` procedure found",
                module.source_path.clone(),
                None,
            )
        })?;

    let mut state = RuntimeState::default();
    execute_function(module, function, Vec::new(), &mut state)
}

fn execute_function(
    module: &MirModule,
    function: &MirFunction,
    args: Vec<RuntimeValue>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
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
    let mut locals: HashMap<LocalId, RuntimeValue> = HashMap::new();
    for (index, value) in args.into_iter().enumerate() {
        let local = &function.locals[index];
        let value = coerce_runtime_value(value, &local.ty, module.source_path.clone(), None)?;
        locals.insert(LocalId(index as u32), value);
    }
    state.frames.push(locals.clone());
    state.frame_allocations.push(Vec::new());
    state.gc_enabled_frames.push(function.gc_enabled);
    let mut current = BasicBlockId(0);

    let result = loop {
        let block = function.blocks.get(current.0 as usize).ok_or_else(|| {
            RuntimeError::message(
                format!("runtime basic block `{}` not found", current.0),
                module.source_path.clone(),
                None,
            )
        })?;
        for statement in &block.statements {
            match statement {
                Statement::Assign { target, value, .. } => {
                    let local = &function.locals[target.local.0 as usize];

                    let value = eval_rvalue(module, value, &locals, Some(&local.ty), state)?;
                    assign_place(
                        module,
                        target,
                        value,
                        &mut locals,
                        &mut state.heap,
                        &local.ty,
                        module.source_path.clone(),
                        Some(statement_span(statement)),
                    )?;
                    if let Some(frame) = state.frames.last_mut() {
                        *frame = locals.clone();
                    }
                }
                Statement::Eval { value, .. } => {
                    let _ = eval_rvalue(module, value, &locals, None, state)?;
                }
            }
        }

        match &block.terminator {
            Terminator::Return {
                value: Some(value),
                source,
            } => {
                let value = eval_operand(value, &locals, &state.heap)?;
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
                let discr = eval_operand(discr, &locals, &state.heap)?;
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
    state.frames.pop();
    if let Some(allocations) = state.frame_allocations.pop() {
        for allocation in allocations {
            state.heap.allocations.remove(&allocation);
        }
    }
    state.gc_enabled_frames.pop();
    result
}

fn eval_rvalue(
    module: &MirModule,
    value: &Rvalue,
    locals: &HashMap<LocalId, RuntimeValue>,
    expected_ty: Option<&Type>,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match value {
        Rvalue::Use {
            operand,
            ty,
            source,
        } => {
            let value = eval_operand(operand, locals, &state.heap)?;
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
            let lhs = eval_operand(lhs, locals, &state.heap)?;
            let rhs = eval_operand(rhs, locals, &state.heap)?;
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
            let lhs = eval_operand(lhs, locals, &state.heap)?;
            let rhs = eval_operand(rhs, locals, &state.heap)?;
            eval_compare(module, source.span, ty, *op, lhs, rhs)
        }
        Rvalue::AggregateStruct { source, ty, fields } => {
            let Type::Aggregate(aggregate) = runtime_effective_type(ty, expected_ty) else {
                return Err(RuntimeError::message(
                    "runtime aggregate rvalue requires a struct type",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            };
            let shape = aggregate_shape(module, &aggregate).ok_or_else(|| {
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
                let value = eval_operand(operand, locals, &state.heap)?;
                values.push(coerce_runtime_value(
                    value,
                    field_ty,
                    module.source_path.clone(),
                    Some(source.span),
                )?);
            }
            Ok(RuntimeValue::Struct(values))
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
            locals,
            state,
        ),
        Rvalue::AddressOf { place, .. } => Ok(RuntimeValue::Pointer(RuntimePointer::Local {
            local: place.local,
            projections: place.projections.clone(),
        })),
        Rvalue::Not { source, operand } => {
            let RuntimeValue::Bool(value) = eval_operand(operand, locals, &state.heap)? else {
                return Err(RuntimeError::message(
                    "runtime logical `not` requires a bool operand",
                    module.source_path.clone(),
                    Some(source.span),
                ));
            };
            Ok(RuntimeValue::Bool(!value))
        }
        Rvalue::GcEnable { .. } => {
            if let Some(enabled) = state.gc_enabled_frames.last_mut() {
                *enabled = true;
            }
            Ok(RuntimeValue::Unit)
        }
        Rvalue::InitGc { .. } => {
            if let Some(enabled) = state.gc_enabled_frames.last_mut() {
                *enabled = true;
            }
            Ok(RuntimeValue::Gc)
        }
        Rvalue::GcAllocator { gc, .. } => {
            let gc = eval_operand(gc, locals, &state.heap)?;
            match gc {
                RuntimeValue::Gc => Ok(RuntimeValue::Allocator(AllocatorKind::Gc)),
                _ => Err(RuntimeError::message(
                    "runtime `GC.allocator()` requires a GC value",
                    module.source_path.clone(),
                    None,
                )),
            }
        }
        Rvalue::Alloc {
            source,
            allocator_value,
            ty,
            element_ty,
            count,
        } => {
            let allocator_value = eval_operand(allocator_value, locals, &state.heap)?;
            let count = eval_operand(count, locals, &state.heap)?;
            eval_alloc(
                module,
                source.span,
                allocator_value,
                runtime_effective_type(ty, expected_ty),
                element_ty,
                count,
                state,
            )
        }
        Rvalue::Collect { source, gc } => {
            let gc = eval_operand(gc, locals, &state.heap)?;
            eval_collect(module, source.span, gc, state)
        }
        Rvalue::Realloc {
            source,
            allocator_value,
            ty,
            value,
            count,
        } => {
            let allocator_value = eval_operand(allocator_value, locals, &state.heap)?;
            let value = eval_operand(value, locals, &state.heap)?;
            let count = eval_operand(count, locals, &state.heap)?;
            eval_realloc(
                module,
                source.span,
                allocator_value,
                runtime_effective_type(ty, expected_ty),
                value,
                count,
                state,
            )
        }
        Rvalue::Free {
            source,
            allocator_value,
            value,
        } => {
            let allocator_value = eval_operand(allocator_value, locals, &state.heap)?;
            let value = eval_operand(value, locals, &state.heap)?;
            eval_free(module, source.span, allocator_value, value, state)
        }
        Rvalue::Call {
            source,
            ty,
            callee,
            args,
            ..
        } => {
            let function = module
                .functions
                .iter()
                .find(|function| function.canonical_name == *callee)
                .ok_or_else(|| {
                    RuntimeError::message(
                        format!("runtime function `{callee}` not found"),
                        module.source_path.clone(),
                        Some(source.span),
                    )
                })?;
            let mut values = Vec::with_capacity(args.len());
            for (index, operand) in args.iter().enumerate() {
                let value = eval_operand(operand, locals, &state.heap)?;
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
            let value = execute_function(module, function, values, state)?;
            let effective_ty = runtime_effective_type(ty, expected_ty);
            coerce_runtime_value(
                value,
                effective_ty,
                module.source_path.clone(),
                Some(source.span),
            )
        }
        Rvalue::SliceIndex {
            source,
            element_ty,
            slice,
            index,
        } => {
            let slice = eval_operand(slice, locals, &state.heap)?;
            let index = eval_operand(index, locals, &state.heap)?;
            eval_slice_index(
                module,
                source.span,
                element_ty,
                slice,
                index,
                expected_ty,
                state,
            )
        }
    }
}

fn runtime_effective_type<'a>(ty: &'a Type, expected_ty: Option<&'a Type>) -> &'a Type {
    if matches!(ty, Type::ConstInt)
        && let Some(expected_ty) = expected_ty
        && is_runtime_integer_type(expected_ty)
    {
        expected_ty
    } else {
        ty
    }
}

fn is_runtime_integer_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::Isize
            | Type::Usize
            | Type::ConstInt
    )
}

pub(crate) fn eval_operand(
    operand: &Operand,
    locals: &HashMap<LocalId, RuntimeValue>,
    heap: &RuntimeHeap,
) -> Result<RuntimeValue, RuntimeError> {
    match operand {
        Operand::Const(Constant::Int(value)) => Ok(RuntimeValue::Int(*value)),
        Operand::Const(Constant::F32(value)) => Ok(RuntimeValue::F32(*value)),
        Operand::Const(Constant::F64(value)) => Ok(RuntimeValue::F64(*value)),
        Operand::Const(Constant::Bool(value)) => Ok(RuntimeValue::Bool(*value)),
        Operand::Const(Constant::String(value)) => Ok(RuntimeValue::String(value.clone())),
        Operand::Const(Constant::Allocator(value)) => Ok(RuntimeValue::Allocator(*value)),
        Operand::Copy(place) => eval_place(place, locals, heap),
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
        _ => false,
    }
}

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
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Isize | Type::ConstInt,
            RuntimeValue::Int(lhs),
            RuntimeValue::Int(rhs),
        ) => match op {
            CompareOp::Lt => lhs < rhs,
            CompareOp::Le => lhs <= rhs,
            CompareOp::Eq => lhs == rhs,
        },
        (
            Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::Usize,
            RuntimeValue::Int(lhs),
            RuntimeValue::Int(rhs),
        ) => {
            let lhs = u64::try_from(lhs).map_err(|_| {
                RuntimeError::message(
                    "runtime unsigned comparison received a negative value",
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            let rhs = u64::try_from(rhs).map_err(|_| {
                RuntimeError::message(
                    "runtime unsigned comparison received a negative value",
                    module.source_path.clone(),
                    Some(span),
                )
            })?;
            match op {
                CompareOp::Lt => lhs < rhs,
                CompareOp::Le => lhs <= rhs,
                CompareOp::Eq => lhs == rhs,
            }
        }
        (Type::F32, RuntimeValue::F32(lhs), RuntimeValue::F32(rhs)) => {
            let lhs = f32::from_bits(lhs);
            let rhs = f32::from_bits(rhs);
            match op {
                CompareOp::Lt => lhs < rhs,
                CompareOp::Le => lhs <= rhs,
                CompareOp::Eq => lhs == rhs,
            }
        }
        (Type::F64, RuntimeValue::F64(lhs), RuntimeValue::F64(rhs)) => {
            let lhs = f64::from_bits(lhs);
            let rhs = f64::from_bits(rhs);
            match op {
                CompareOp::Lt => lhs < rhs,
                CompareOp::Le => lhs <= rhs,
                CompareOp::Eq => lhs == rhs,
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

fn eval_slice_index(
    module: &MirModule,
    span: Span,
    element_ty: &Type,
    slice: RuntimeValue,
    index: RuntimeValue,
    expected_ty: Option<&Type>,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let RuntimeValue::Slice(slice) = slice else {
        return Err(RuntimeError::message(
            "runtime slice indexing requires a slice value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let RuntimeValue::Int(index) = index else {
        return Err(RuntimeError::message(
            "runtime slice indexing requires an integer index",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let index = usize::try_from(index).map_err(|_| {
        RuntimeError::message(
            "runtime slice index must be non-negative",
            module.source_path.clone(),
            Some(span),
        )
    })?;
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
    let value = state
        .heap
        .allocations
        .get(&allocation)
        .and_then(|allocation| allocation.elements.get(index))
        .cloned()
        .ok_or_else(|| {
            RuntimeError::message(
                "runtime slice index out of bounds",
                module.source_path.clone(),
                Some(span),
            )
        })?;
    coerce_runtime_value(
        value,
        runtime_effective_type(element_ty, expected_ty),
        module.source_path.clone(),
        Some(span),
    )
}

fn eval_alloc(
    module: &MirModule,
    span: Span,
    allocator_value: RuntimeValue,
    result_ty: &Type,
    element_ty: &Type,
    count: RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    require_allocator_result_type(module, span, allocator, result_ty)?;
    let RuntimeValue::Int(count) = count else {
        return Err(RuntimeError::message(
            "runtime allocation requires an integer count",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let count = usize::try_from(count).map_err(|_| {
        RuntimeError::message(
            "runtime allocation count must be non-negative",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    if matches!(allocator, AllocatorKind::Gc) && !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "@create(.gc_alloc, ...) and @alloc(.gc_alloc, ...) require a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let mut elements = Vec::with_capacity(count);
    for _ in 0..count {
        elements.push(default_runtime_value_for_type(module, element_ty)?);
    }
    let allocation = state.heap.allocate(allocator, elements);
    if matches!(allocator, AllocatorKind::Stack) {
        state
            .frame_allocations
            .last_mut()
            .expect("runtime stack allocation requires an active frame")
            .push(allocation);
    }
    match result_ty {
        Type::Pointer { .. } => Ok(RuntimeValue::Pointer(RuntimePointer::Heap {
            allocation,
            element_index: 0,
            projections: Vec::new(),
        })),
        Type::Slice { .. } => Ok(RuntimeValue::Slice(RuntimeSlice {
            allocation: Some(allocation),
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
    gc: RuntimeValue,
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
            "@collect(.gc_alloc) requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let collected = state.heap.collect_garbage(&state.frames);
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
    allocator_value: RuntimeValue,
    result_ty: &Type,
    value: RuntimeValue,
    count: RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    require_allocator_result_type(module, span, allocator, result_ty)?;
    if matches!(allocator, AllocatorKind::Arena | AllocatorKind::Stack) {
        return Err(RuntimeError::message(
            format!(
                "@realloc currently does not support `{}`",
                allocator.display()
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let RuntimeValue::Int(count) = count else {
        return Err(RuntimeError::message(
            "runtime reallocation requires an integer count",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let new_len = usize::try_from(count).map_err(|_| {
        RuntimeError::message(
            "runtime reallocation count must be non-negative",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    if matches!(allocator, AllocatorKind::Gc) && !state.current_frame_gc_enabled() {
        return Err(RuntimeError::message(
            "@realloc(.gc_alloc, ...) requires a GC-enabled procedure",
            module.source_path.clone(),
            Some(span),
        ));
    }
    let RuntimeValue::Slice(slice) = value else {
        return Err(RuntimeError::message(
            "@realloc expects a slice value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let Some(old_allocation) = slice.allocation else {
        return Err(RuntimeError::message(
            "@realloc expects a heap-backed slice",
            module.source_path.clone(),
            Some(span),
        ));
    };
    let old_elements = state
        .heap
        .clone_elements_for_realloc(old_allocation, allocator, module.source_path.clone(), span)?;
    let mut new_elements = Vec::with_capacity(new_len);
    let preserved_len = old_elements.len().min(new_len);
    for element in old_elements.into_iter().take(preserved_len) {
        new_elements.push(element);
    }
    let element_ty = match result_ty {
        Type::Slice { element, .. } => element.as_ref(),
        _ => {
            return Err(RuntimeError::message(
                "@realloc requires a slice result type",
                module.source_path.clone(),
                Some(span),
            ))
        }
    };
    for _ in preserved_len..new_len {
        new_elements.push(default_runtime_value_for_type(module, element_ty)?);
    }
    let allocation = state.heap.allocate(allocator, new_elements);
    if matches!(allocator, AllocatorKind::C) {
        state
            .heap
            .free_c_allocation(old_allocation, module.source_path.clone(), span)?;
    }
    Ok(RuntimeValue::Slice(RuntimeSlice {
        allocation: Some(allocation),
        len: new_len,
    }))
}

fn eval_free(
    module: &MirModule,
    span: Span,
    allocator_value: RuntimeValue,
    value: RuntimeValue,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let allocator = require_allocator_value(module, span, allocator_value)?;
    if !matches!(allocator, AllocatorKind::C) {
        return Err(RuntimeError::message(
            format!(
                "@free currently only supports `{}`",
                AllocatorKind::C.display()
            ),
            module.source_path.clone(),
            Some(span),
        ));
    }
    let allocation = match value {
        RuntimeValue::Pointer(RuntimePointer::Heap { allocation, .. }) => allocation,
        RuntimeValue::Slice(RuntimeSlice {
            allocation: Some(allocation),
            ..
        }) => allocation,
        RuntimeValue::Pointer(RuntimePointer::Dangling)
        | RuntimeValue::Pointer(RuntimePointer::Local { .. })
        | RuntimeValue::Slice(RuntimeSlice { allocation: None, .. }) => {
            return Err(RuntimeError::message(
                "@free expects a heap-backed pointer or slice",
                module.source_path.clone(),
                Some(span),
            ));
        }
        _ => {
            return Err(RuntimeError::message(
                "@free expects a pointer or slice value",
                module.source_path.clone(),
                Some(span),
            ));
        }
    };
    state.heap.free_c_allocation(allocation, module.source_path.clone(), span)?;
    Ok(RuntimeValue::Unit)
}

fn require_allocator_value(
    module: &MirModule,
    span: Span,
    allocator_value: RuntimeValue,
) -> Result<AllocatorKind, RuntimeError> {
    let RuntimeValue::Allocator(actual) = allocator_value else {
        return Err(RuntimeError::message(
            "runtime allocation requires an allocator value",
            module.source_path.clone(),
            Some(span),
        ));
    };
    Ok(actual)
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

impl RuntimeHeap {
    fn allocate(
        &mut self,
        allocator: AllocatorKind,
        elements: Vec<RuntimeValue>,
    ) -> RuntimeAllocationId {
        let id = RuntimeAllocationId(self.next_id);
        self.next_id += 1;
        self.allocations
            .insert(id, RuntimeAllocation { allocator, elements });
        id
    }

    fn collect_garbage(&mut self, frames: &[HashMap<LocalId, RuntimeValue>]) -> usize {
        let mut reachable = HashSet::new();
        for frame in frames {
            for value in frame.values() {
                self.mark_value(value, &mut reachable);
            }
        }
        let before = self.allocations.len();
        self.allocations.retain(|allocation_id, allocation| {
            !matches!(allocation.allocator, AllocatorKind::Gc)
                || reachable.contains(allocation_id)
        });
        before
            .saturating_sub(self.allocations.len())
    }

    fn free_c_allocation(
        &mut self,
        allocation: RuntimeAllocationId,
        source_path: Option<String>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        let Some(record) = self.allocations.get(&allocation) else {
            return Err(RuntimeError::message(
                "attempted to free an unknown allocation",
                source_path,
                Some(span),
            ));
        };
        if !matches!(record.allocator, AllocatorKind::C) {
            return Err(RuntimeError::message(
                "attempted to free a non-`.c_alloc` allocation",
                source_path,
                Some(span),
            ));
        }
        self.allocations.remove(&allocation);
        Ok(())
    }

    fn clone_elements_for_realloc(
        &self,
        allocation: RuntimeAllocationId,
        allocator: AllocatorKind,
        source_path: Option<String>,
        span: Span,
    ) -> Result<Vec<RuntimeValue>, RuntimeError> {
        let Some(record) = self.allocations.get(&allocation) else {
            return Err(RuntimeError::message(
                "attempted to realloc an unknown allocation",
                source_path,
                Some(span),
            ));
        };
        if record.allocator != allocator {
            return Err(RuntimeError::message(
                format!(
                    "attempted to realloc `{}` storage with `{}`",
                    record.allocator.display(),
                    allocator.display()
                ),
                source_path,
                Some(span),
            ));
        }
        Ok(record.elements.clone())
    }

    fn mark_value(
        &self,
        value: &RuntimeValue,
        reachable: &mut HashSet<RuntimeAllocationId>,
    ) {
        match value {
            RuntimeValue::Int(_)
            | RuntimeValue::F32(_)
            | RuntimeValue::F64(_)
            | RuntimeValue::Bool(_)
            | RuntimeValue::Allocator(_)
            | RuntimeValue::Gc
            | RuntimeValue::String(_)
            | RuntimeValue::Unit => {}
            RuntimeValue::Struct(fields) => {
                for field in fields {
                    self.mark_value(field, reachable);
                }
            }
            RuntimeValue::Option(value) => {
                if let Some(value) = value {
                    self.mark_value(value, reachable);
                }
            }
            RuntimeValue::Slice(slice) => {
                if let Some(allocation) = slice.allocation {
                    self.mark_allocation(allocation, reachable);
                }
            }
            RuntimeValue::Pointer(pointer) => {
                if let RuntimePointer::Heap { allocation, .. } = pointer {
                    self.mark_allocation(*allocation, reachable);
                }
            }
        }
    }

    fn mark_allocation(
        &self,
        allocation: RuntimeAllocationId,
        reachable: &mut HashSet<RuntimeAllocationId>,
    ) {
        if !reachable.insert(allocation) {
            return;
        }
        let Some(allocation) = self.allocations.get(&allocation) else {
            return;
        };
        if !matches!(allocation.allocator, AllocatorKind::Gc) {
            return;
        }
        for element in &allocation.elements {
            self.mark_value(element, reachable);
        }
    }
}

impl RuntimeState {
    fn current_frame_gc_enabled(&self) -> bool {
        self.gc_enabled_frames.last().copied().unwrap_or(false)
    }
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
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::Isize => "isize",
        Type::Usize => "usize",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice { .. } => "slice",
        Type::ManyPointer { .. } => "many-pointer",
        Type::Option(_) => "option",
        Type::ErrorUnion { .. } => "error union",
        Type::Pointer { .. } => "pointer",
        Type::Proc { .. } => "proc",
        Type::Aggregate(_) => "struct",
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
    locals: &HashMap<LocalId, RuntimeValue>,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match ty {
        Type::Aggregate(aggregate) => {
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
                    eval_operand(payload, locals, &state.heap)?,
                    payload_ty,
                    module.source_path.clone(),
                    Some(span),
                )?;
            }
            Ok(RuntimeValue::Struct(values))
        }
        Type::Option(inner) => match (variant_index, payload) {
            (0, None) => Ok(RuntimeValue::Option(None)),
            (1, Some(payload)) => Ok(RuntimeValue::Option(Some(Box::new(coerce_runtime_value(
                eval_operand(payload, locals, &state.heap)?,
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
                        eval_operand(payload, locals, &state.heap)?,
                        error,
                        module.source_path.clone(),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
                (1, Some(payload)) => {
                    values[2] = coerce_runtime_value(
                        eval_operand(payload, locals, &state.heap)?,
                        ok,
                        module.source_path.clone(),
                        Some(span),
                    )?;
                    Ok(RuntimeValue::Struct(values))
                }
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
        | Type::Isize
        | Type::Usize
        | Type::ConstInt => Ok(RuntimeValue::Int(0)),
        Type::String => Ok(RuntimeValue::String(String::new())),
        Type::Allocator => Ok(RuntimeValue::Allocator(AllocatorKind::C)),
        Type::Gc => Ok(RuntimeValue::Gc),
        Type::Slice { .. } => Ok(RuntimeValue::Slice(RuntimeSlice {
            allocation: None,
            len: 0,
        })),
        Type::Pointer { .. } | Type::ManyPointer { .. } => {
            Ok(RuntimeValue::Pointer(RuntimePointer::Dangling))
        }
        Type::Aggregate(aggregate) => {
            let shape = aggregate_shape(module, &aggregate).ok_or_else(|| {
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
        Type::Unit => Ok(RuntimeValue::Unit),
        Type::Type
        | Type::Abi
        | Type::Target
        | Type::TargetKind
        | Type::TargetArch
        | Type::TargetOs
        | Type::Link
        | Type::LinkSet
        | Type::Proc { .. }
        | Type::Module(_)
        | Type::Unknown
        | Type::ConstFloat => {
            Err(RuntimeError::message(
                format!(
                    "runtime default value for `{}` is not implemented",
                    display_type(ty)
                ),
                module.source_path.clone(),
                None,
            ))
        }
    }
}
