use ysa_sema::Type;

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
