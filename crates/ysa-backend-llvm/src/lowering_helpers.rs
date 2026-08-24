use inkwell::values::BasicValueEnum;
use ysa_mir::{MirFunction, MirModule, Operand, Place};
use ysa_sema::{BinaryOp, Type};

use super::{BackendError, FunctionLowerer, mir_struct_shape};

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
        BinaryOp::AddSat => "+|",
        BinaryOp::SubSat => "-|",
        BinaryOp::MulSat => "*|",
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
    mir.operand_type(function, operand)
        .map_err(|error| BackendError::InvalidMir(error.message))
}

pub(super) fn place_type_from_locals(
    locals: &[ysa_mir::Local],
    place: &Place,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    mir.place_type_from_locals(locals, place)
        .map_err(|error| BackendError::InvalidMir(error.message))
}

pub(super) fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
        Type::Allocator => "Allocator",
        Type::Gc => "GC",
        Type::Abi => "Abi",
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
        Type::USize => "usize",
        Type::ISize => "isize",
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

pub(super) fn projected_field_type(
    ty: &Type,
    index: u32,
    mir: &MirModule,
) -> Result<Type, BackendError> {
    mir.projected_field_type(ty, index)
        .map_err(|error| BackendError::InvalidMir(error.message))
}

pub(super) fn lower_variant_value<'ctx>(
    lowerer: &mut FunctionLowerer<'ctx, '_, '_, '_>,
    ty: &Type,
    variant_index: u32,
    payload: Option<&Operand>,
) -> Result<BasicValueEnum<'ctx>, BackendError> {
    match ty {
        Type::Aggregate(aggregate) => {
            lower_aggregate_variant(lowerer, aggregate, variant_index, payload)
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

fn lower_aggregate_variant<'ctx>(
    lowerer: &mut FunctionLowerer<'ctx, '_, '_, '_>,
    aggregate: &ysa_sema::AggregateType,
    variant_index: u32,
    payload: Option<&Operand>,
) -> Result<BasicValueEnum<'ctx>, BackendError> {
    let key = lowerer
        .module
        .mir
        .structs
        .key_for_aggregate(aggregate)
        .ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "aggregate `{}` has unresolved semantic identity",
                aggregate.name
            ))
        })?;
    let struct_ty = lowerer
        .module
        .struct_types
        .get(key)
        .copied()
        .ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM tag type for `{}`", aggregate.name))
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
        BackendError::InvalidMir(format!("tag discriminant missing for `{}`", aggregate.name))
    })?;
    let discr_int_ty = lowerer.module.lower_basic_type(discr_ty)?.into_int_type();
    let mut value = lowerer
        .builder
        .build_insert_value(
            struct_ty.const_zero(),
            discr_int_ty.const_int(u64::from(variant_index), false),
            0,
            "tag_index",
        )
        .map_err(|error| BackendError::Llvm(error.to_string()))?
        .into_struct_value();
    if let Some(payload) = payload {
        let payload = lowerer.lower_operand_with_type(payload, Some(payload_ty))?;
        value = lowerer
            .builder
            .build_insert_value(
                value,
                payload,
                crate::llvm_index(payload_slot, "variant payload slot")?,
                "tag_payload",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_struct_value();
    }
    Ok(value.into())
}
