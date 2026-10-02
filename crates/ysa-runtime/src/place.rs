use ysa_diagnostics::Span;
use ysa_mir::{LocalId, MirModule, Place, PlaceIndex, Projection, Statement};
use ysa_sema::Type;

use crate::{
    eval::{display_type, local_value, local_value_mut, set_local_value},
    heap::{RuntimeLocals, RuntimeState},
    types::{RuntimeAllocationId, RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeValue},
};

#[derive(Clone, Debug)]
struct ResolvedRuntimePlace {
    root: RuntimePlaceRoot,
    projections: Vec<Projection>,
    /// Declared type of the place after all projections, when known. Used to
    /// decode union member reads and encode union member writes.
    root_ty: Option<Type>,
}

#[derive(Clone, Copy, Debug)]
enum RuntimePlaceRoot {
    StringByte(u8),
    Frame {
        frame: RuntimeFrameId,
        local: LocalId,
    },
    Heap {
        allocation: RuntimeAllocationId,
        element_index: usize,
    },
}

pub(crate) fn eval_place(
    module: &MirModule,
    place: &Place,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let resolved = resolve_runtime_place(module, place, frame, state, None, None)?;
    eval_resolved_union_aware(module, &resolved, state)
}

/// Evaluates a resolved place, decoding union member storage at field steps.
///
/// The walked declared type starts at the resolved root's type and advances
/// through each projection; whenever the current value is union storage, the
/// next field projection reinterprets its bits as the member type.
fn eval_resolved_union_aware(
    module: &MirModule,
    resolved: &ResolvedRuntimePlace,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let Some(mut walked_ty) = resolved.root_ty.clone() else {
        return eval_resolved_place(resolved, state);
    };
    let mut value = eval_place_root(resolved.root, state)?;
    for projection in &resolved.projections {
        match projection {
            Projection::Field(index) => {
                let member_ty = module
                    .projected_field_type(&walked_ty, *index)
                    .map_err(|error| RuntimeError::message(error.message, None, None))?;
                if let RuntimeValue::Union { bits } = value {
                    value = crate::union::bits_to_scalar(bits, &member_ty);
                } else {
                    value = eval_value_projection(value, projection)?;
                }
                walked_ty = member_ty;
            }
            Projection::Index(_) => {
                advance_walked_index_type(&mut walked_ty)?;
                value = eval_value_projection(value, projection)?;
            }
            Projection::Deref => {
                return Err(RuntimeError::message(
                    "runtime dereference must be resolved before place evaluation",
                    None,
                    None,
                ));
            }
        }
    }
    Ok(value)
}

/// Steps a walked type through one index projection onto its element type.
fn advance_walked_index_type(walked_ty: &mut Type) -> Result<(), RuntimeError> {
    let element = match walked_ty {
        Type::FixedArray { element, .. }
        | Type::Slice { element, .. }
        | Type::UnknownArray { element, .. } => element.as_ref().clone(),
        other => {
            return Err(RuntimeError::message(
                format!(
                    "runtime index projection requires a sequence type, found `{}`",
                    other.display()
                ),
                None,
                None,
            ));
        }
    };
    *walked_ty = element;
    Ok(())
}

pub(crate) fn address_of_place(
    module: &MirModule,
    place: &Place,
    frame: RuntimeFrameId,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimePointer, RuntimeError> {
    let resolved = resolve_runtime_place(module, place, frame, state, source_path, span)?;
    Ok(match resolved.root {
        RuntimePlaceRoot::StringByte(_) => {
            return Err(RuntimeError::message(
                "cannot take the address of a temporary string byte",
                None,
                None,
            ));
        }
        RuntimePlaceRoot::Frame { frame, local } => RuntimePointer::Frame {
            frame,
            local,
            projections: resolved.projections,
        },
        RuntimePlaceRoot::Heap {
            allocation,
            element_index,
        } => RuntimePointer::Heap {
            allocation,
            element_index,
            projections: resolved.projections,
        },
    })
}

pub(crate) fn eval_pointer(
    module: &MirModule,
    pointer: &RuntimePointer,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimeValue, RuntimeError> {
    if let RuntimePointer::String { bytes, byte_index } = pointer {
        return bytes
            .as_bytes()
            .get(*byte_index)
            .copied()
            .map(|byte| RuntimeValue::Int(i64::from(byte)))
            .ok_or_else(|| {
                RuntimeError::message("runtime string pointer is out of bounds", source_path, span)
            });
    }
    let resolved = resolved_pointer(module, pointer, state);
    eval_resolved_union_aware(module, &resolved, state)
}

pub(crate) fn assign_pointer(
    module: &MirModule,
    pointer: &RuntimePointer,
    value: RuntimeValue,
    state: &mut RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    if matches!(pointer, RuntimePointer::String { .. }) {
        return Err(RuntimeError::message(
            "cannot assign through an immutable string pointer",
            source_path,
            span,
        ));
    }
    let resolved = resolved_pointer(module, pointer, state);
    let start_ty = pointer_root_type(module, pointer, state);
    match union_member_write(
        module,
        start_ty.as_ref(),
        &resolved.projections,
        &value,
        source_path.as_ref(),
        span,
    ) {
        Some(Ok(encoded)) => {
            let mut truncated = resolved;
            truncated.projections.pop();
            truncated.root_ty = None;
            assign_resolved_place(&truncated, encoded, state, source_path, span)
        }
        Some(Err(error)) => Err(error),
        None => assign_resolved_place(&resolved, value, state, source_path, span),
    }
}

/// Returns the declared type of a frame local, when the frame is live.
fn pointer_root_declared_type(
    module: &MirModule,
    state: &RuntimeState,
    frame: RuntimeFrameId,
    local: LocalId,
) -> Option<Type> {
    let function_id = state.frame(frame)?.function;
    let function = module.function(function_id)?;
    function.locals.get(local.0 as usize).map(|l| l.ty.clone())
}

/// Returns the declared root type behind a runtime pointer, when known.
fn pointer_root_type(
    module: &MirModule,
    pointer: &RuntimePointer,
    state: &RuntimeState,
) -> Option<Type> {
    match pointer {
        RuntimePointer::Frame { frame, local, .. } => {
            let function_id = state.frame(*frame)?.function;
            let function = module.function(function_id)?;
            Some(function.locals.get(local.0 as usize)?.ty.clone())
        }
        RuntimePointer::Heap { allocation, .. } => {
            state.heap.allocation(*allocation)?.element_type.clone()
        }
        _ => None,
    }
}

/// Encodes a union member write into whole-union storage replacement.
///
/// Returns `None` when the write does not target a union member; `Some(Ok)`
/// yields the encoded union value to store through the truncated place.
fn union_member_write(
    module: &MirModule,
    start_ty: Option<&Type>,
    projections: &[Projection],
    value: &RuntimeValue,
    source_path: Option<&String>,
    span: Option<Span>,
) -> Option<Result<RuntimeValue, RuntimeError>> {
    let Projection::Field(_) = projections.last()? else {
        return None;
    };
    let mut walked = start_ty.cloned()?;
    for projection in &projections[..projections.len() - 1] {
        match projection {
            Projection::Field(index) => {
                walked = module.projected_field_type(&walked.clone(), *index).ok()?;
            }
            Projection::Index(_) => {
                let mut walked_mut = walked;
                advance_walked_index_type(&mut walked_mut).ok()?;
                walked = walked_mut;
            }
            Projection::Deref => return None,
        }
    }
    let Type::Aggregate(aggregate) = &walked else {
        return None;
    };
    let is_union = module
        .structs
        .get_aggregate(aggregate)
        .is_some_and(|shape| shape.kind == ysa_mir::MirAggregateKind::Union);
    if !is_union {
        return None;
    }
    let member_ty = module
        .projected_field_type(
            &walked,
            match projections.last()? {
                Projection::Field(index) => *index,
                _ => return None,
            },
        )
        .ok()?;
    match crate::union::scalar_to_bits(value, &member_ty, source_path, span) {
        Ok(bits) => Some(Ok(RuntimeValue::Union { bits })),
        Err(error) => Some(Err(error)),
    }
}

fn resolved_pointer(
    module: &MirModule,
    pointer: &RuntimePointer,
    state: &RuntimeState,
) -> ResolvedRuntimePlace {
    let root_ty = match pointer {
        RuntimePointer::Frame { frame, local, .. } => {
            pointer_root_declared_type(module, state, *frame, *local)
        }
        RuntimePointer::Heap { allocation, .. } => state
            .heap
            .allocation(*allocation)
            .and_then(|record| record.element_type.clone()),
        _ => None,
    };
    let root = match pointer {
        RuntimePointer::Frame { frame, local, .. } => RuntimePlaceRoot::Frame {
            frame: *frame,
            local: *local,
        },
        RuntimePointer::Heap {
            allocation,
            element_index,
            ..
        } => RuntimePlaceRoot::Heap {
            allocation: *allocation,
            element_index: *element_index,
        },
        _ => {
            return ResolvedRuntimePlace {
                root: RuntimePlaceRoot::StringByte(0),
                projections: Vec::new(),
                root_ty: None,
            };
        }
    };
    ResolvedRuntimePlace {
        root,
        projections: pointer.projections().to_vec(),
        root_ty,
    }
}

#[derive(Clone)]
pub(crate) struct AssignContext {
    pub(crate) root_ty: Type,
    pub(crate) source_path: Option<String>,
    pub(crate) span: Option<Span>,
}

pub(crate) fn assign_place(
    module: &MirModule,
    place: &Place,
    value: RuntimeValue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
    context: AssignContext,
) -> Result<(), RuntimeError> {
    let AssignContext {
        root_ty,
        source_path,
        span,
    } = context;
    let resolved = resolve_runtime_place(module, place, frame, state, source_path.clone(), span)?;
    let target_ty = place_target_type(module, place, &root_ty, source_path.as_ref(), span)?;
    let value = coerce_runtime_value(value, &target_ty, source_path.clone(), span)?;
    if resolved.projections.last().is_some() {
        match union_member_write(
            module,
            Some(&root_ty),
            &resolved.projections,
            &value,
            source_path.as_ref(),
            span,
        ) {
            Some(Ok(encoded)) => {
                let mut truncated = resolved;
                truncated.projections.pop();
                truncated.root_ty = None;
                return assign_resolved_place(&truncated, encoded, state, source_path, span);
            }
            Some(Err(error)) => return Err(error),
            None => {}
        }
    }
    assign_resolved_place(&resolved, value, state, source_path, span)
}

fn assign_projected_value(
    current: &mut RuntimeValue,
    projections: &[Projection],
    value: RuntimeValue,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let Some((first, rest)) = projections.split_first() else {
        *current = value;
        return Ok(());
    };

    match first {
        Projection::Deref => Err(RuntimeError::message(
            "runtime pointer assignment must be resolved before projection assignment",
            source_path,
            span,
        )),
        Projection::Index(_) => Err(RuntimeError::message(
            "runtime slice index assignment must be resolved before projection assignment",
            source_path,
            span,
        )),
        Projection::Field(index) => match current {
            RuntimeValue::Struct(fields) => {
                let field = fields.get_mut(*index as usize).ok_or_else(|| {
                    RuntimeError::message(
                        "runtime field index out of bounds",
                        source_path.clone(),
                        span,
                    )
                })?;
                assign_projected_value(field, rest, value, source_path, span)
            }
            RuntimeValue::Option(Some(payload)) => match index {
                1 => assign_projected_value(payload.as_mut(), rest, value, source_path, span),
                _ => Err(RuntimeError::message(
                    "runtime option field assignment on unsupported field",
                    source_path,
                    span,
                )),
            },
            RuntimeValue::Option(None) => Err(RuntimeError::message(
                "runtime option payload assignment requires `Some`",
                source_path,
                span,
            )),
            _ => Err(RuntimeError::message(
                "runtime field assignment on non-struct value",
                source_path,
                span,
            )),
        },
    }
}

fn assign_resolved_place(
    place: &ResolvedRuntimePlace,
    value: RuntimeValue,
    state: &mut RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    match place.root {
        RuntimePlaceRoot::StringByte(_) => Err(RuntimeError::message(
            "cannot assign to an immutable string byte",
            source_path,
            span,
        )),
        RuntimePlaceRoot::Frame { frame, local } => {
            let locals = &mut state
                .frame_mut(frame)
                .ok_or_else(|| {
                    RuntimeError::message(
                        "runtime pointer references a frame that is no longer live",
                        source_path.clone(),
                        span,
                    )
                })?
                .locals;
            if place.projections.is_empty() {
                return set_local_value(locals, local, value, source_path, span);
            }
            let root = local_value_mut(
                locals,
                local,
                "uninitialized local",
                source_path.clone(),
                span,
            )?;
            assign_projected_value(root, &place.projections, value, source_path, span)
        }
        RuntimePlaceRoot::Heap {
            allocation,
            element_index,
        } => {
            let allocation = state.heap.allocation_mut(allocation).ok_or_else(|| {
                RuntimeError::message(
                    "runtime heap allocation not found (possibly freed)",
                    source_path.clone(),
                    span,
                )
            })?;
            let root = allocation.elements.get_mut(element_index).ok_or_else(|| {
                RuntimeError::message(
                    "runtime heap element index out of bounds",
                    source_path.clone(),
                    span,
                )
            })?;
            assign_projected_value(root, &place.projections, value, source_path, span)
        }
    }
}

fn resolve_runtime_place(
    module: &MirModule,
    place: &Place,
    frame: RuntimeFrameId,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<ResolvedRuntimePlace, RuntimeError> {
    let function_id = state
        .frame(frame)
        .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?
        .function;
    let function = module
        .function(function_id)
        .ok_or_else(|| RuntimeError::message("runtime frame function is missing", None, None))?;
    // The stored root type is the declared type of the root local; the
    // union-aware walkers step it through the projections themselves.
    let root_ty = function
        .locals
        .get(place.local.0 as usize)
        .map(|local| local.ty.clone());
    let mut resolved = ResolvedRuntimePlace {
        root: RuntimePlaceRoot::Frame {
            frame,
            local: place.local,
        },
        projections: Vec::new(),
        root_ty: root_ty.clone(),
    };

    for projection in &place.projections {
        match projection {
            Projection::Field(index) => {
                resolved.projections.push(Projection::Field(*index));
            }
            Projection::Index(index) => {
                resolve_index_projection(
                    &mut resolved,
                    index,
                    frame,
                    state,
                    source_path.clone(),
                    span,
                )?;
            }
            Projection::Deref => {
                let pointer_value = eval_resolved_place(&resolved, state)?;
                let RuntimeValue::Pointer(pointer) = pointer_value else {
                    return Err(RuntimeError::message(
                        "runtime dereference on non-pointer value",
                        source_path,
                        span,
                    ));
                };
                resolved = match pointer {
                    RuntimePointer::TypeTrace(_) => {
                        return Err(RuntimeError::message(
                            "a type visitor entry point cannot be dereferenced",
                            source_path,
                            span,
                        ));
                    }
                    RuntimePointer::Dangling => {
                        return Err(RuntimeError::message(
                            "runtime dereference on dangling pointer",
                            source_path,
                            span,
                        ));
                    }
                    RuntimePointer::String { .. } => {
                        return Err(RuntimeError::message(
                            "runtime string pointer dereference must be indexed",
                            source_path,
                            span,
                        ));
                    }
                    RuntimePointer::Frame {
                        frame: inner_frame,
                        local,
                        projections,
                    } => ResolvedRuntimePlace {
                        root: RuntimePlaceRoot::Frame {
                            frame: inner_frame,
                            local,
                        },
                        projections,
                        root_ty: pointer_root_declared_type(module, state, inner_frame, local),
                    },
                    RuntimePointer::Heap {
                        allocation,
                        element_index,
                        projections,
                    } => ResolvedRuntimePlace {
                        root: RuntimePlaceRoot::Heap {
                            allocation,
                            element_index,
                        },
                        projections,
                        root_ty: state
                            .heap
                            .allocation(allocation)
                            .and_then(|record| record.element_type.clone()),
                    },
                };
            }
        }
    }

    Ok(resolved)
}

#[expect(
    clippy::too_many_lines,
    reason = "index resolution covers slices, arrays, and their bounds checks"
)]
fn resolve_index_projection(
    resolved: &mut ResolvedRuntimePlace,
    place_index: &PlaceIndex,
    frame: RuntimeFrameId,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let index = place_index;
    let value = eval_resolved_place(resolved, state)?;
    let locals = &state
        .frame(frame)
        .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?
        .locals;
    let index = eval_place_index(index, locals, source_path.clone(), span)?;
    let index = usize::try_from(index).map_err(|_| {
        RuntimeError::message(
            "runtime index must be non-negative",
            source_path.clone(),
            span,
        )
    })?;
    match value {
        RuntimeValue::Slice(slice) => {
            if index >= slice.len {
                return Err(RuntimeError::message(
                    "runtime slice index out of bounds",
                    source_path,
                    span,
                ));
            }
            let allocation = slice.allocation.ok_or_else(|| {
                RuntimeError::message("runtime slice has no backing allocation", None, None)
            })?;
            *resolved = ResolvedRuntimePlace {
                root: RuntimePlaceRoot::Heap {
                    allocation,
                    element_index: slice.offset + index,
                },
                projections: Vec::new(),
                root_ty: None,
            };
        }
        RuntimeValue::Pointer(RuntimePointer::Heap {
            allocation,
            element_index,
            projections,
        }) if projections.is_empty() => {
            *resolved = ResolvedRuntimePlace {
                root: RuntimePlaceRoot::Heap {
                    allocation,
                    element_index: element_index + index,
                },
                projections: Vec::new(),
                root_ty: None,
            };
        }
        RuntimeValue::Pointer(RuntimePointer::Dangling) => {
            return Err(RuntimeError::message(
                "runtime indexing on dangling unknown-length array",
                source_path,
                span,
            ));
        }
        RuntimeValue::Pointer(RuntimePointer::String { bytes, byte_index }) => {
            let absolute = byte_index.checked_add(index).ok_or_else(|| {
                RuntimeError::message("runtime string index overflow", source_path.clone(), span)
            })?;
            let byte = bytes.as_bytes().get(absolute).copied().ok_or_else(|| {
                RuntimeError::message("runtime string index out of bounds", source_path, span)
            })?;
            *resolved = ResolvedRuntimePlace {
                root: RuntimePlaceRoot::StringByte(byte),
                projections: Vec::new(),
                root_ty: None,
            };
        }
        RuntimeValue::Pointer(RuntimePointer::Frame { .. } | RuntimePointer::Heap { .. }) => {
            return Err(RuntimeError::message(
                "runtime unknown-length array indexing requires a flat heap pointer",
                source_path,
                span,
            ));
        }
        RuntimeValue::Struct(values) => {
            if index >= values.len() {
                return Err(RuntimeError::message(
                    "runtime fixed array index out of bounds",
                    source_path,
                    span,
                ));
            }
            let index = u32::try_from(index).map_err(|_| {
                RuntimeError::message(
                    "runtime fixed array index is too large",
                    source_path.clone(),
                    span,
                )
            })?;
            resolved.projections.push(Projection::Field(index));
        }
        _ => {
            return Err(RuntimeError::message(
                "runtime index projection requires a sequence value",
                source_path,
                span,
            ));
        }
    }
    Ok(())
}

fn eval_place_index(
    index: &PlaceIndex,
    locals: &RuntimeLocals,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<i64, RuntimeError> {
    match index {
        PlaceIndex::Const(value) => Ok(*value),
        PlaceIndex::Local(local) => {
            let RuntimeValue::Int(value) = local_value(
                locals,
                *local,
                "uninitialized local used as slice index",
                source_path.clone(),
                span,
            )?
            .clone() else {
                return Err(RuntimeError::message(
                    "runtime index projection requires an integer index",
                    source_path,
                    span,
                ));
            };
            Ok(value)
        }
    }
}

fn eval_resolved_place(
    place: &ResolvedRuntimePlace,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let mut value = eval_place_root(place.root, state)?;
    for projection in &place.projections {
        value = eval_value_projection(value, projection)?;
    }
    Ok(value)
}

fn eval_place_root(
    root: RuntimePlaceRoot,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    match root {
        RuntimePlaceRoot::StringByte(byte) => Ok(RuntimeValue::Int(i64::from(byte))),
        RuntimePlaceRoot::Frame { frame, local } => {
            let locals = &state
                .frame(frame)
                .ok_or_else(|| {
                    RuntimeError::message(
                        "runtime pointer references a frame that is no longer live",
                        None,
                        None,
                    )
                })?
                .locals;
            Ok(local_value(locals, local, "uninitialized local", None, None)?.clone())
        }
        RuntimePlaceRoot::Heap {
            allocation,
            element_index,
        } => Ok(state
            .heap
            .allocation(allocation)
            .and_then(|allocation| allocation.elements.get(element_index))
            .cloned()
            .ok_or_else(|| {
                RuntimeError::message(
                    "runtime heap element not found (possibly freed)",
                    None,
                    None,
                )
            })?),
    }
}

fn eval_value_projection(
    value: RuntimeValue,
    projection: &Projection,
) -> Result<RuntimeValue, RuntimeError> {
    match projection {
        Projection::Field(index) => eval_field_projection(value, *index),
        Projection::Deref => Err(RuntimeError::message(
            "runtime dereference must be resolved before place evaluation",
            None,
            None,
        )),
        Projection::Index(_) => Err(RuntimeError::message(
            "runtime index projection must be resolved before place evaluation",
            None,
            None,
        )),
    }
}

fn eval_field_projection(value: RuntimeValue, index: u32) -> Result<RuntimeValue, RuntimeError> {
    match value {
        RuntimeValue::String(value) => match index {
            0 => i64::try_from(value.len())
                .map(RuntimeValue::Int)
                .map_err(|_| {
                    RuntimeError::message(
                        "runtime string length exceeds the signed integer range",
                        None,
                        None,
                    )
                }),
            1 => Ok(RuntimeValue::Pointer(RuntimePointer::String {
                bytes: value,
                byte_index: 0,
            })),
            _ => Err(RuntimeError::message(
                "runtime string field projection on unsupported field",
                None,
                None,
            )),
        },
        RuntimeValue::Struct(fields) => fields
            .get(index as usize)
            .cloned()
            .ok_or_else(|| RuntimeError::message("runtime field index out of bounds", None, None)),
        RuntimeValue::Option(payload) => match index {
            0 => Ok(RuntimeValue::Bool(payload.is_some())),
            1 => payload.map(|value| *value).ok_or_else(|| {
                RuntimeError::message("runtime option payload access requires `Some`", None, None)
            }),
            _ => Err(RuntimeError::message(
                "runtime option field projection on unsupported field",
                None,
                None,
            )),
        },
        RuntimeValue::Slice(slice) => match index {
            0 => i64::try_from(slice.len)
                .map(RuntimeValue::Int)
                .map_err(|_| {
                    RuntimeError::message(
                        "runtime slice length exceeds the signed integer range",
                        None,
                        None,
                    )
                }),
            1 => Ok(RuntimeValue::Pointer(match slice.allocation {
                Some(allocation) => RuntimePointer::Heap {
                    allocation,
                    element_index: slice.offset,
                    projections: Vec::new(),
                },
                None => RuntimePointer::Dangling,
            })),
            _ => Err(RuntimeError::message(
                "runtime slice field projection on unsupported field",
                None,
                None,
            )),
        },
        other => Err(RuntimeError::message(
            format!(
                "runtime field projection on non-struct value `{}`",
                runtime_value_kind(&other)
            ),
            None,
            None,
        )),
    }
}

fn runtime_value_kind(value: &RuntimeValue) -> &'static str {
    match value {
        RuntimeValue::Int(_) => "integer",
        RuntimeValue::F32(_) => "f32",
        RuntimeValue::F64(_) => "f64",
        RuntimeValue::Bool(_) => "boolean",
        RuntimeValue::String(_) => "string",
        RuntimeValue::Struct(_) => "struct",
        RuntimeValue::Union { .. } => "union",
        RuntimeValue::Option(_) => "option",
        RuntimeValue::Slice(_) => "slice",
        RuntimeValue::Pointer(_) => "pointer",
        RuntimeValue::ProcRef(_) => "procedure",
        RuntimeValue::Closure { .. } => "closure",
        RuntimeValue::ProtocolObject { .. } => "protocol object",
        RuntimeValue::Allocator(_) => "allocator",
        RuntimeValue::Gc => "garbage collector",
        RuntimeValue::Null => "null",
        RuntimeValue::Unit => "void",
    }
}
pub(crate) fn place_target_type(
    module: &MirModule,
    place: &Place,
    root_ty: &Type,
    source_path: Option<&String>,
    span: Option<Span>,
) -> Result<Type, RuntimeError> {
    module
        .project_place_type(root_ty, &place.projections)
        .map_err(|error| RuntimeError::message(error.message, source_path.cloned(), span))
}

#[expect(
    clippy::too_many_lines,
    reason = "runtime coercion rules are enumerated per target type"
)]
pub(crate) fn coerce_runtime_value(
    value: RuntimeValue,
    ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimeValue, RuntimeError> {
    if let Type::Atomic(inner) = ty {
        return coerce_runtime_value(value, inner, source_path, span);
    }
    match (value, ty) {
        (RuntimeValue::Int(value), Type::I8) => i8::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `i8`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::I16) => i16::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `i16`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::I32) => i32::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `i32`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::I64 | Type::ISize | Type::ConstInt) => {
            Ok(RuntimeValue::Int(value))
        }
        (RuntimeValue::Int(value), Type::U8) => u8::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `u8`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::U16) => u16::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `u16`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::U32) => u32::try_from(value)
            .map(|value| RuntimeValue::Int(i64::from(value)))
            .map_err(|_| {
                RuntimeError::message("integer value does not fit in `u32`", source_path, span)
            }),
        (RuntimeValue::Int(value), Type::U64 | Type::USize) => u64::try_from(value)
            .map_err(|_| {
                RuntimeError::message(
                    "integer value does not fit in unsigned type",
                    source_path.clone(),
                    span,
                )
            })
            .and_then(|value| {
                i64::try_from(value).map(RuntimeValue::Int).map_err(|_| {
                    RuntimeError::message(
                        "runtime unsigned values above i64 are not implemented yet",
                        source_path,
                        span,
                    )
                })
            }),
        (RuntimeValue::Int(value), Type::Flags { repr, .. }) => match repr {
            ysa_sema::FlagsRepr::U8 => u8::try_from(value).map(i64::from).map_err(|_| ()),
            ysa_sema::FlagsRepr::U16 => u16::try_from(value).map(i64::from).map_err(|_| ()),
            ysa_sema::FlagsRepr::U32 => u32::try_from(value).map(i64::from).map_err(|_| ()),
            ysa_sema::FlagsRepr::U64 => Ok(value),
            ysa_sema::FlagsRepr::Invalid => Err(()),
        }
        .map(RuntimeValue::Int)
        .map_err(|()| {
            RuntimeError::message(
                "flags value does not fit its backing type",
                source_path,
                span,
            )
        }),
        (RuntimeValue::F32(value), Type::F32) => Ok(RuntimeValue::F32(value)),
        (RuntimeValue::F64(value), Type::F64) => Ok(RuntimeValue::F64(value)),
        (value @ RuntimeValue::Bool(_), Type::Bool)
        | (value @ RuntimeValue::String(_), Type::String)
        | (value @ RuntimeValue::Allocator(_), Type::Allocator)
        | (value @ RuntimeValue::Gc, Type::Gc)
        | (
            value @ (RuntimeValue::Struct(_) | RuntimeValue::Union { .. }),
            Type::Aggregate(_) | Type::FixedArray { .. },
        )
        | (value @ RuntimeValue::Slice(_), Type::Slice { .. })
        | (
            value @ (RuntimeValue::Pointer(_) | RuntimeValue::Null),
            Type::Pointer { .. } | Type::UnknownArray { .. },
        )
        | (value @ (RuntimeValue::ProcRef(_) | RuntimeValue::Closure { .. }), Type::Proc { .. })
        | (value @ RuntimeValue::ProtocolObject { .. }, Type::DynamicProtocol(_))
        | (value @ RuntimeValue::Unit, Type::Unit) => Ok(value),
        (RuntimeValue::Option(None), Type::Option(_)) => Ok(RuntimeValue::Option(None)),
        (RuntimeValue::Option(Some(value)), Type::Option(inner)) => Ok(RuntimeValue::Option(Some(
            Box::new(coerce_runtime_value(*value, inner, source_path, span)?),
        ))),
        (RuntimeValue::Struct(fields), Type::ErrorUnion { error, payload })
            if fields.len() == 3 =>
        {
            Ok(RuntimeValue::Struct(vec![
                coerce_runtime_value(fields[0].clone(), &Type::Bool, source_path.clone(), span)?,
                coerce_runtime_value(fields[1].clone(), error, source_path.clone(), span)?,
                coerce_runtime_value(fields[2].clone(), payload, source_path, span)?,
            ]))
        }
        (_, Type::Unknown) => Ok(RuntimeValue::Unit),
        (_, other) => Err(RuntimeError::message(
            format!("cannot coerce runtime value into `{}`", display_type(other)),
            source_path,
            span,
        )),
    }
}

pub(crate) fn statement_span(statement: &Statement) -> Span {
    match statement {
        Statement::Asm { source, .. }
        | Statement::Assign { source, .. }
        | Statement::Eval { source, .. } => source.span,
    }
}
