use ysa_diagnostics::Span;
use ysa_mir::MirModule;
use ysa_sema::Type;

use crate::types::{RuntimeError, RuntimeValue};

pub(super) fn eval_string_pointer_index(
    module: &MirModule,
    span: Span,
    bytes: &str,
    byte_index: usize,
    index: usize,
) -> Result<RuntimeValue, RuntimeError> {
    let absolute = byte_index.checked_add(index).ok_or_else(|| {
        RuntimeError::message(
            "runtime string index overflow",
            module.source_path.clone(),
            Some(span),
        )
    })?;
    bytes
        .as_bytes()
        .get(absolute)
        .copied()
        .map(|byte| RuntimeValue::Int(i64::from(byte)))
        .ok_or_else(|| {
            RuntimeError::message(
                "runtime string index out of bounds",
                module.source_path.clone(),
                Some(span),
            )
        })
}

pub(super) fn runtime_effective_type<'a>(ty: &'a Type, expected_ty: Option<&'a Type>) -> &'a Type {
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
            | Type::USize
            | Type::ISize
            | Type::ConstInt
    )
}
