use std::sync::Arc;

use inkwell::values::BasicValueEnum;
use ysa_mir::{Constant, MirFunction, MirModule, Operand, Place, Projection};
use ysa_sema::{BinaryOp, Type};

use super::{BackendError, FunctionLowerer, aggregate_key, llvm_struct_type, mir_struct_shape};

pub(super) fn op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::FloatAdd => "+.",
        BinaryOp::FloatSub => "-.",
        BinaryOp::FloatMul => "*.",
        BinaryOp::FloatDiv => "/.",
        BinaryOp::FloatRem => "%.",
        BinaryOp::AddWrap => "+%",
        BinaryOp::SubWrap => "-%",
        BinaryOp::MulWrap => "*%",
        BinaryOp::BitAnd => "bAnd",
        BinaryOp::BitOr => "bOr",
        BinaryOp::BitXor => "bXor",
        BinaryOp::BitShl => "bShl",
        BinaryOp::BitShr => "bShr",
        BinaryOp::BitRotL => "bRotL",
        BinaryOp::BitRotR => "bRotR",
    }
}

pub(super) fn operand_type(
    function: &MirFunction,
    operand: &Operand,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    match operand {
        Operand::Const(Constant::Int(_)) => Ok(Type::ConstInt),
        Operand::Const(Constant::F32(_)) => Ok(Type::F32),
        Operand::Const(Constant::F64(_)) => Ok(Type::F64),
        Operand::Const(Constant::Bool(_)) => Ok(Type::Bool),
        Operand::Const(Constant::String(_)) => Ok(Type::String),
        Operand::Const(Constant::Allocator(_)) => Ok(Type::Allocator),
        Operand::Const(Constant::Null(ty)) => Ok(ty.clone()),
        Operand::Const(Constant::ProcRef { ty, .. }) => Ok(ty.clone()),
        Operand::Copy(place) => mir_place_type(function, place, mir),
    }
}

pub(super) fn mir_place_type(
    function: &MirFunction,
    place: &Place,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    place_type_from_locals(
        &function.locals,
        place,
        mir,
        "index projection requires an indexable place",
    )
}

pub(super) fn place_type_from_locals(
    locals: &[ysa_mir::Local],
    place: &Place,
    mir: &MirModule,
    invalid_index_message: &'static str,
) -> Result<Type, BackendError> {
    let mut current_ty = locals
        .get(place.local.0 as usize)
        .map(|local| local.ty.clone())
        .ok_or_else(|| {
            BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
        })?;
    for projection in &place.projections {
        match projection {
            Projection::Deref => match current_ty {
                Type::Pointer { pointee, .. } => current_ty = pointee.as_ref().clone(),
                _ => {
                    return Err(BackendError::InvalidMir(
                        "deref projection requires a pointer-typed place".to_string(),
                    ));
                }
            },
            Projection::Index(_) => match current_ty {
                Type::Slice { element, .. }
                | Type::UnknownArray { element, .. }
                | Type::FixedArray { element, .. } => current_ty = element.as_ref().clone(),
                _ => {
                    return Err(BackendError::InvalidMir(invalid_index_message.to_string()));
                }
            },
            Projection::Field(index) => {
                current_ty = projected_field_type(&current_ty, *index, mir)?;
            }
        }
    }
    Ok(current_ty)
}

pub(super) fn display_type(ty: &Type) -> &'static str {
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
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice { .. } => "slice",
        Type::UnknownArray { .. } => "unknown-length array",
        Type::FixedArray { .. } => "fixed array",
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

pub(super) fn projected_field_type(
    ty: &Type,
    index: u32,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let shape = mir_struct_shape(mir, aggregate).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing MIR struct shape for `{}`",
                    aggregate.name
                ))
            })?;
            shape
                .field_types
                .get(index as usize)
                .cloned()
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "field index {} out of bounds for `{}`",
                        index, aggregate.name
                    ))
                })
        }
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => match index {
            0 => Ok(Type::U64),
            1 => Ok(Type::UnknownArray {
                element: element.clone(),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            }),
            other => Err(BackendError::InvalidMir(format!(
                "slice field index {other} out of bounds"
            ))),
        },
        Type::Option(inner) => match index {
            0 => Ok(Type::Bool),
            1 => Ok(inner.as_ref().clone()),
            other => Err(BackendError::InvalidMir(format!(
                "option field index {other} out of bounds"
            ))),
        },
        Type::ErrorUnion { error, payload } => match index {
            0 => Ok(Type::Bool),
            1 => Ok(error.as_ref().clone()),
            2 => Ok(payload.as_ref().clone()),
            other => Err(BackendError::InvalidMir(format!(
                "error union field index {other} out of bounds"
            ))),
        },
        Type::String => match index {
            0 => Ok(Type::U64),
            1 => Ok(Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            }),
            other => Err(BackendError::InvalidMir(format!(
                "string field index {other} out of bounds"
            ))),
        },
        other => Err(BackendError::Unsupported(format!(
            "field projection on `{}` is not implemented for LLVM",
            display_type(other)
        ))),
    }
}

pub(super) fn lower_variant_value<'ctx, 'mir, 'm>(
    lowerer: &mut FunctionLowerer<'ctx, '_, 'mir, 'm>,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
) -> Result<BasicValueEnum<'ctx>, BackendError> {
    match ty {
        Type::Aggregate(aggregate) => {
            let struct_ty = lowerer
                .module
                .struct_types
                .get(&aggregate_key(aggregate))
                .copied()
                .or_else(|| llvm_struct_type(&lowerer.module.struct_types, aggregate))
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing LLVM tag type for `{}`",
                        aggregate.name
                    ))
                })?;
            let shape = mir_struct_shape(lowerer.module.mir, aggregate).ok_or_else(|| {
                BackendError::InvalidMir(format!("missing MIR tag shape for `{}`", aggregate.name))
            })?;
            let payload_slot = 1 + (variant_index as usize);
            let payload_ty = shape.field_types.get(payload_slot).ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "tag payload slot {} out of bounds for `{}`",
                    payload_slot, aggregate.name
                ))
            })?;
            let discr_ty = shape.field_types.first().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "tag discriminant missing for `{}`",
                    aggregate.name
                ))
            })?;
            let discr_int_ty = lowerer.module.lower_basic_type(discr_ty)?.into_int_type();
            let mut aggregate_value = struct_ty.const_zero();
            aggregate_value = lowerer
                .builder
                .build_insert_value(
                    aggregate_value,
                    discr_int_ty.const_int(u64::from(variant_index), false),
                    0,
                    "tag_index",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            if let Some(payload) = payload {
                let payload = lowerer.lower_operand_with_type(payload, Some(payload_ty))?;
                aggregate_value = lowerer
                    .builder
                    .build_insert_value(
                        aggregate_value,
                        payload,
                        payload_slot as u32,
                        "tag_payload",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
            }
            Ok(aggregate_value.into())
        }
        Type::Option(inner) => {
            let option_ty = lowerer.module.lower_basic_type(ty)?.into_struct_type();
            let mut aggregate = option_ty.get_undef();
            aggregate = lowerer
                .builder
                .build_insert_value(
                    aggregate,
                    lowerer
                        .context()
                        .bool_type()
                        .const_int(u64::from(variant_index), false),
                    0,
                    "option_tag",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            match (variant_index, payload) {
                (0, None) => Ok(aggregate.into()),
                (1, Some(payload)) => {
                    let payload = lowerer.lower_operand_with_type(payload, Some(inner))?;
                    aggregate = lowerer
                        .builder
                        .build_insert_value(aggregate, payload, 1, "option_payload")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                    Ok(aggregate.into())
                }
                (0, Some(_)) => Err(BackendError::InvalidMir(
                    "none variant cannot carry a payload".to_string(),
                )),
                (1, None) => Err(BackendError::InvalidMir(
                    "some variant requires a payload".to_string(),
                )),
                _ => Err(BackendError::InvalidMir(
                    "option variant index out of bounds".to_string(),
                )),
            }
        }
        Type::ErrorUnion { error, payload: ok } => {
            let union_ty = lowerer.module.lower_basic_type(ty)?.into_struct_type();
            let mut aggregate = union_ty.get_undef();
            aggregate = lowerer
                .builder
                .build_insert_value(
                    aggregate,
                    lowerer
                        .context()
                        .bool_type()
                        .const_int(u64::from(variant_index), false),
                    0,
                    "error_union_tag",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
            match (variant_index, payload) {
                (0, Some(payload)) => {
                    let payload = lowerer.lower_operand_with_type(payload, Some(error))?;
                    aggregate = lowerer
                        .builder
                        .build_insert_value(aggregate, payload, 1, "error_union_err")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                    Ok(aggregate.into())
                }
                (1, Some(payload)) => {
                    let payload = lowerer.lower_operand_with_type(payload, Some(ok))?;
                    aggregate = lowerer
                        .builder
                        .build_insert_value(aggregate, payload, 2, "error_union_ok")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                    Ok(aggregate.into())
                }
                (1, None) if ok.as_ref() == &Type::Unit => Ok(aggregate.into()),
                (0 | 1, None) => Err(BackendError::InvalidMir(
                    "error union variant requires a payload".to_string(),
                )),
                _ => Err(BackendError::InvalidMir(
                    "error union variant index out of bounds".to_string(),
                )),
            }
        }
        _ => Err(BackendError::InvalidMir(format!(
            "variant rvalue requires a variant type, got `{}`",
            display_type(ty)
        ))),
    }
}
