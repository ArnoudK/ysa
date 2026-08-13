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
    place: &Place,
    frame: RuntimeFrameId,
    state: &RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let resolved = resolve_runtime_place(place, frame, state, None, None)?;
    eval_resolved_place(&resolved, state)
}

pub(crate) fn address_of_place(
    place: &Place,
    frame: RuntimeFrameId,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimePointer, RuntimeError> {
    let resolved = resolve_runtime_place(place, frame, state, source_path, span)?;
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
    let resolved = resolved_pointer(pointer, source_path, span)?;
    eval_resolved_place(&resolved, state)
}

pub(crate) fn assign_pointer(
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
    let resolved = resolved_pointer(pointer, source_path.clone(), span)?;
    assign_resolved_place(&resolved, value, state, source_path, span)
}

fn resolved_pointer(
    pointer: &RuntimePointer,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<ResolvedRuntimePlace, RuntimeError> {
    match pointer {
        RuntimePointer::Frame {
            frame,
            local,
            projections,
        } => Ok(ResolvedRuntimePlace {
            root: RuntimePlaceRoot::Frame {
                frame: *frame,
                local: *local,
            },
            projections: projections.clone(),
        }),
        RuntimePointer::Heap {
            allocation,
            element_index,
            projections,
        } => Ok(ResolvedRuntimePlace {
            root: RuntimePlaceRoot::Heap {
                allocation: *allocation,
                element_index: *element_index,
            },
            projections: projections.clone(),
        }),
        RuntimePointer::Dangling => Err(RuntimeError::message(
            "atomic operation used a dangling pointer",
            source_path,
            span,
        )),
        RuntimePointer::String { .. } => Err(RuntimeError::message(
            "runtime string pointer cannot be resolved as mutable storage",
            source_path,
            span,
        )),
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
    let resolved = resolve_runtime_place(place, frame, state, source_path.clone(), span)?;
    let target_ty = place_target_type(module, place, &root_ty, source_path.as_ref(), span)?;
    let value = coerce_runtime_value(value, &target_ty, source_path.clone(), span)?;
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
    place: &Place,
    frame: RuntimeFrameId,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<ResolvedRuntimePlace, RuntimeError> {
    let mut resolved = ResolvedRuntimePlace {
        root: RuntimePlaceRoot::Frame {
            frame,
            local: place.local,
        },
        projections: Vec::new(),
    };

    for projection in &place.projections {
        match projection {
            Projection::Field(index) => resolved.projections.push(Projection::Field(*index)),
            Projection::Index(index) => resolve_index_projection(
                &mut resolved,
                index,
                frame,
                state,
                source_path.clone(),
                span,
            )?,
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
                        frame,
                        local,
                        projections,
                    } => ResolvedRuntimePlace {
                        root: RuntimePlaceRoot::Frame { frame, local },
                        projections,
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
                    },
                };
            }
        }
    }

    Ok(resolved)
}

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
        (RuntimeValue::Int(value), Type::I64 | Type::ConstInt) => Ok(RuntimeValue::Int(value)),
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
        (RuntimeValue::Int(value), Type::U64) => u64::try_from(value)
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
        | (value @ RuntimeValue::Struct(_), Type::Aggregate(_) | Type::FixedArray { .. })
        | (value @ RuntimeValue::Slice(_), Type::Slice { .. })
        | (value @ RuntimeValue::Pointer(_), Type::Pointer { .. } | Type::UnknownArray { .. })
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
        Statement::Assign { source, .. } | Statement::Eval { source, .. } => source.span,
    }
}
