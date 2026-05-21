use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_mir::{LocalId, MirModule, Place, PlaceIndex, Projection, Statement};
use ysa_sema::Type;

use crate::{
    eval::{RuntimeHeap, display_type},
    types::{RuntimeAllocationId, RuntimeError, RuntimePointer, RuntimeValue},
};

#[derive(Clone, Debug)]
struct ResolvedRuntimePlace {
    root: RuntimePlaceRoot,
    projections: Vec<Projection>,
}

#[derive(Clone, Copy, Debug)]
enum RuntimePlaceRoot {
    Local(LocalId),
    Heap {
        allocation: RuntimeAllocationId,
        element_index: usize,
    },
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

pub(crate) fn eval_place(
    place: &Place,
    locals: &HashMap<LocalId, RuntimeValue>,
    heap: &RuntimeHeap,
) -> Result<RuntimeValue, RuntimeError> {
    let resolved = resolve_runtime_place(place, locals, heap, None, None)?;
    eval_resolved_place(&resolved, locals, heap)
}

pub(crate) fn assign_place(
    module: &MirModule,
    place: &Place,
    value: RuntimeValue,
    locals: &mut HashMap<LocalId, RuntimeValue>,
    heap: &mut RuntimeHeap,
    root_ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let resolved = resolve_runtime_place(place, locals, heap, source_path.clone(), span)?;
    let target_ty = place_target_type(module, place, root_ty, source_path.clone(), span)?;
    let value = coerce_runtime_value(value, &target_ty, source_path.clone(), span)?;
    assign_resolved_place(&resolved, value, locals, heap, source_path, span)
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
    locals: &mut HashMap<LocalId, RuntimeValue>,
    heap: &mut RuntimeHeap,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    match place.root {
        RuntimePlaceRoot::Local(local) => {
            if place.projections.is_empty() {
                locals.insert(local, value);
                return Ok(());
            }
            let root = locals.get_mut(&local).ok_or_else(|| {
                RuntimeError::message("uninitialized local", source_path.clone(), span)
            })?;
            assign_projected_value(root, &place.projections, value, source_path, span)
        }
        RuntimePlaceRoot::Heap {
            allocation,
            element_index,
        } => {
            let allocation = heap.allocations.get_mut(&allocation).ok_or_else(|| {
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
    locals: &HashMap<LocalId, RuntimeValue>,
    heap: &RuntimeHeap,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<ResolvedRuntimePlace, RuntimeError> {
    let mut resolved = ResolvedRuntimePlace {
        root: RuntimePlaceRoot::Local(place.local),
        projections: Vec::new(),
    };

    for projection in &place.projections {
        match projection {
            Projection::Field(index) => resolved.projections.push(Projection::Field(*index)),
            Projection::Index(index) => {
                let value = eval_resolved_place(&resolved, locals, heap)?;
                let index = eval_place_index(index, locals, heap, source_path.clone(), span)?;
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
                            RuntimeError::message(
                                "runtime slice has no backing allocation",
                                source_path.clone(),
                                span,
                            )
                        })?;
                        resolved = ResolvedRuntimePlace {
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
                        resolved = ResolvedRuntimePlace {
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
                    RuntimeValue::Pointer(RuntimePointer::Local { .. })
                    | RuntimeValue::Pointer(RuntimePointer::Heap { .. }) => {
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
            }
            Projection::Deref => {
                let pointer_value = eval_resolved_place(&resolved, locals, heap)?;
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
                    RuntimePointer::Local { local, projections } => ResolvedRuntimePlace {
                        root: RuntimePlaceRoot::Local(local),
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

fn eval_place_index(
    index: &PlaceIndex,
    locals: &HashMap<LocalId, RuntimeValue>,
    _heap: &RuntimeHeap,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<i64, RuntimeError> {
    match index {
        PlaceIndex::Const(value) => Ok(*value),
        PlaceIndex::Local(local) => {
            let RuntimeValue::Int(value) = locals.get(local).cloned().ok_or_else(|| {
                RuntimeError::message(
                    "uninitialized local used as slice index",
                    source_path.clone(),
                    span,
                )
            })?
            else {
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
    locals: &HashMap<LocalId, RuntimeValue>,
    heap: &RuntimeHeap,
) -> Result<RuntimeValue, RuntimeError> {
    let mut value = match place.root {
        RuntimePlaceRoot::Local(local) => locals
            .get(&local)
            .cloned()
            .ok_or_else(|| RuntimeError::message("uninitialized local", None, None))?,
        RuntimePlaceRoot::Heap {
            allocation,
            element_index,
        } => heap
            .allocations
            .get(&allocation)
            .and_then(|allocation| allocation.elements.get(element_index))
            .cloned()
            .ok_or_else(|| {
                RuntimeError::message(
                    "runtime heap element not found (possibly freed)",
                    None,
                    None,
                )
            })?,
    };

    for projection in &place.projections {
        match projection {
            Projection::Deref => {
                return Err(RuntimeError::message(
                    "runtime dereference must be resolved before place evaluation",
                    None,
                    None,
                ));
            }
            Projection::Index(_) => {
                return Err(RuntimeError::message(
                    "runtime index projection must be resolved before place evaluation",
                    None,
                    None,
                ));
            }
            Projection::Field(index) => match value {
                RuntimeValue::Struct(fields) => {
                    value = fields.get(*index as usize).cloned().ok_or_else(|| {
                        RuntimeError::message("runtime field index out of bounds", None, None)
                    })?;
                }
                RuntimeValue::Option(payload) => match index {
                    0 => value = RuntimeValue::Bool(payload.is_some()),
                    1 => {
                        value = payload.map(|value| *value).ok_or_else(|| {
                            RuntimeError::message(
                                "runtime option payload access requires `Some`",
                                None,
                                None,
                            )
                        })?;
                    }
                    _ => {
                        return Err(RuntimeError::message(
                            "runtime option field projection on unsupported field",
                            None,
                            None,
                        ));
                    }
                },
                RuntimeValue::Slice(slice) => match index {
                    0 => value = RuntimeValue::Int(slice.len as i64),
                    1 => {
                        value = RuntimeValue::Pointer(match slice.allocation {
                            Some(allocation) => RuntimePointer::Heap {
                                allocation,
                                element_index: slice.offset,
                                projections: Vec::new(),
                            },
                            None => RuntimePointer::Dangling,
                        });
                    }
                    _ => {
                        return Err(RuntimeError::message(
                            "runtime slice field projection on unsupported field",
                            None,
                            None,
                        ));
                    }
                },
                _ => {
                    return Err(RuntimeError::message(
                        "runtime field projection on non-struct value",
                        None,
                        None,
                    ));
                }
            },
        }
    }

    Ok(value)
}

pub(crate) fn place_target_type(
    module: &MirModule,
    place: &Place,
    root_ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<Type, RuntimeError> {
    let mut current_ty = root_ty.clone();
    for projection in &place.projections {
        match projection {
            Projection::Deref => match current_ty {
                Type::Pointer { pointee, .. } => current_ty = pointee.as_ref().clone(),
                _ => {
                    return Err(RuntimeError::message(
                        "runtime dereference requires a pointer-typed place",
                        source_path.clone(),
                        span,
                    ));
                }
            },
            Projection::Index(_) => match current_ty {
                Type::Slice { element, .. }
                | Type::UnknownArray { element, .. }
                | Type::FixedArray { element, .. } => current_ty = element.as_ref().clone(),
                _ => {
                    return Err(RuntimeError::message(
                        "runtime index projection requires a slice or unknown-length array place",
                        source_path.clone(),
                        span,
                    ));
                }
            },
            Projection::Field(index) => {
                current_ty = match &current_ty {
                    Type::Aggregate(aggregate) => {
                        let shape = aggregate_shape(module, aggregate).ok_or_else(|| {
                            RuntimeError::message(
                                format!("runtime struct shape missing for `{}`", aggregate.name),
                                source_path.clone(),
                                span,
                            )
                        })?;
                        shape
                            .field_types
                            .get(*index as usize)
                            .cloned()
                            .ok_or_else(|| {
                                RuntimeError::message(
                                    format!(
                                        "runtime field index out of bounds for `{}`",
                                        aggregate.name
                                    ),
                                    source_path.clone(),
                                    span,
                                )
                            })?
                    }
                    Type::Option(inner) => match index {
                        0 => Type::Bool,
                        1 => inner.as_ref().clone(),
                        _ => {
                            return Err(RuntimeError::message(
                                "runtime option field projection on unsupported field",
                                source_path.clone(),
                                span,
                            ));
                        }
                    },
                    Type::ErrorUnion { error, payload } => match index {
                        0 => Type::Bool,
                        1 => error.as_ref().clone(),
                        2 => payload.as_ref().clone(),
                        _ => {
                            return Err(RuntimeError::message(
                                "runtime error union field projection on unsupported field",
                                source_path.clone(),
                                span,
                            ));
                        }
                    },
                    Type::Slice {
                        element,
                        zero_terminated: _,
                        gc_managed,
                        allocator,
                        mutable,
                    } => match index {
                        0 => Type::U64,
                        1 => Type::UnknownArray {
                            element: element.clone(),
                            zero_terminated: false,
                            mutable: *mutable,
                            gc_managed: *gc_managed,
                            allocator: *allocator,
                        },
                        _ => {
                            return Err(RuntimeError::message(
                                "runtime slice field projection on unsupported field",
                                source_path.clone(),
                                span,
                            ));
                        }
                    },
                    _ => {
                        return Err(RuntimeError::message(
                            "runtime field projection requires an aggregate-typed place",
                            source_path.clone(),
                            span,
                        ));
                    }
                };
            }
        }
    }
    Ok(current_ty)
}

pub(crate) fn coerce_runtime_value(
    value: RuntimeValue,
    ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimeValue, RuntimeError> {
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
        (RuntimeValue::F32(value), Type::F32) => Ok(RuntimeValue::F32(value)),
        (RuntimeValue::F64(value), Type::F64) => Ok(RuntimeValue::F64(value)),
        (value @ RuntimeValue::Bool(_), Type::Bool)
        | (value @ RuntimeValue::String(_), Type::String)
        | (value @ RuntimeValue::Allocator(_), Type::Allocator)
        | (value @ RuntimeValue::Gc, Type::Gc)
        | (value @ RuntimeValue::Struct(_), Type::Aggregate(_))
        | (value @ RuntimeValue::Struct(_), Type::FixedArray { .. })
        | (value @ RuntimeValue::Slice(_), Type::Slice { .. })
        | (value @ RuntimeValue::Pointer(_), Type::Pointer { .. })
        | (value @ RuntimeValue::Pointer(_), Type::UnknownArray { .. })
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
