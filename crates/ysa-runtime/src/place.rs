use std::collections::HashMap;

use ysa_diagnostics::Span;
use ysa_mir::{LocalId, MirModule, Place, Projection, Statement};
use ysa_sema::Type;

use crate::{
    eval::display_type,
    types::{RuntimeError, RuntimePointer, RuntimeValue},
};

pub(crate) fn eval_place(
    place: &Place,
    locals: &HashMap<LocalId, RuntimeValue>,
) -> Result<RuntimeValue, RuntimeError> {
    let mut value = locals
        .get(&place.local)
        .cloned()
        .ok_or_else(|| RuntimeError::message("uninitialized local", None, None))?;

    let mut index = 0usize;
    while index < place.projections.len() {
        match &place.projections[index] {
            Projection::Deref => {
                let RuntimeValue::Pointer(pointer) = value else {
                    return Err(RuntimeError::message(
                        "runtime dereference on non-pointer value",
                        None,
                        None,
                    ));
                };
                let mut deref_place = Place {
                    local: pointer.local,
                    projections: pointer.projections.clone(),
                };
                deref_place
                    .projections
                    .extend_from_slice(&place.projections[index + 1..]);
                return eval_place(&deref_place, locals);
            }
            Projection::Field(index) => match value {
                RuntimeValue::Struct(fields) => {
                    value = fields.get(*index as usize).cloned().ok_or_else(|| {
                        RuntimeError::message("runtime field index out of bounds", None, None)
                    })?;
                }
                RuntimeValue::Slice(items) => match index {
                    0 => value = RuntimeValue::Int(items.len() as i64),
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
        index += 1;
    }

    Ok(value)
}

pub(crate) fn assign_place(
    module: &MirModule,
    place: &Place,
    value: RuntimeValue,
    locals: &mut HashMap<LocalId, RuntimeValue>,
    root_ty: &Type,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let target_ty = place_target_type(module, place, root_ty, source_path.clone(), span)?;
    let value = coerce_runtime_value(value, &target_ty, source_path.clone(), span)?;
    if place.projections.is_empty() {
        locals.insert(place.local, value);
        return Ok(());
    }

    if matches!(place.projections.first(), Some(Projection::Deref)) {
        let pointer = locals.get(&place.local).cloned().ok_or_else(|| {
            RuntimeError::message("uninitialized local", source_path.clone(), span)
        })?;
        let RuntimeValue::Pointer(RuntimePointer { local, projections }) = pointer else {
            return Err(RuntimeError::message(
                "runtime dereference on non-pointer value",
                source_path,
                span,
            ));
        };
        let mut deref_place = Place { local, projections };
        deref_place
            .projections
            .extend_from_slice(&place.projections[1..]);
        let deref_root_ty = match root_ty {
            Type::Pointer { pointee, .. } => pointee.as_ref(),
            _ => {
                return Err(RuntimeError::message(
                    "runtime dereference requires a pointer-typed place",
                    source_path,
                    span,
                ));
            }
        };
        return assign_place(
            module,
            &deref_place,
            value,
            locals,
            deref_root_ty,
            source_path,
            span,
        );
    }

    let root = locals
        .get_mut(&place.local)
        .ok_or_else(|| RuntimeError::message("uninitialized local", source_path.clone(), span))?;
    assign_projected_value(root, &place.projections, value, source_path, span)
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
            "runtime pointer assignment is not implemented yet",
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
            _ => Err(RuntimeError::message(
                "runtime field assignment on non-struct value",
                source_path,
                span,
            )),
        },
    }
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
            Projection::Field(index) => {
                let Type::Struct(name) = &current_ty else {
                    return Err(RuntimeError::message(
                        "runtime field projection requires a struct-typed place",
                        source_path.clone(),
                        span,
                    ));
                };
                let shape = module.structs.get(name).ok_or_else(|| {
                    RuntimeError::message(
                        format!("runtime struct shape missing for `{name}`"),
                        source_path.clone(),
                        span,
                    )
                })?;
                current_ty = shape
                    .field_types
                    .get(*index as usize)
                    .cloned()
                    .ok_or_else(|| {
                        RuntimeError::message(
                            format!("runtime field index out of bounds for `{name}`"),
                            source_path.clone(),
                            span,
                        )
                    })?;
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
        (RuntimeValue::Int(value), Type::I64 | Type::ConstInt | Type::Isize) => {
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
        (RuntimeValue::Int(value), Type::U64 | Type::Usize) => u64::try_from(value)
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
        (value @ RuntimeValue::Bool(_), Type::Bool)
        | (value @ RuntimeValue::String(_), Type::String)
        | (value @ RuntimeValue::Struct(_), Type::Struct(_))
        | (value @ RuntimeValue::Slice(_), Type::Slice(_))
        | (value @ RuntimeValue::Pointer(_), Type::Pointer { .. })
        | (value @ RuntimeValue::Unit, Type::Unit) => Ok(value),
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
