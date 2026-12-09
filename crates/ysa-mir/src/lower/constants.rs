use super::helpers::{local_id_for_name, lower_expr_place};
use super::shapes::field_projection_index;
use super::{
    CompareOp, Constant, Expr, ExprKind, LocalIds, Operand, Place, PlaceProjections, Projection,
    SemaCompareOp, StructLoweringTable, Type,
};

pub(super) fn expr_can_lower_to_operand(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_) => true,
        ExprKind::Deref(base) | ExprKind::Field(base, _) => expr_is_named_place(base),
        _ => false,
    }
}

/// Whether `expr` names storage through a local: a name, or a field or
/// dereference of one. A projection of a literal or call is a value instead,
/// and so is a projection of a name that lowers to a constant, such as a
/// module string constant, which has no storage.
fn expr_is_named_place(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Name(_) => constant_from_expr_with_hint(expr, None).is_none(),
        ExprKind::Deref(base) | ExprKind::Field(base, _) => expr_is_named_place(base),
        _ => false,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "semantic analysis has already verified that contextual f32 constants are representable"
)]
pub(super) fn lower_simple_operand_with_hint(
    expr: &Expr,
    expected_ty: Option<&Type>,
    struct_info: &StructLoweringTable,
    local_ids: &LocalIds,
) -> Result<Operand, String> {
    if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
        return Ok(Operand::Const(constant));
    }

    Ok(match &expr.kind {
        ExprKind::Int(value) => Operand::Const(Constant::Int(*value)),
        ExprKind::Float(bits) => match contextual_operand_type(expr, expected_ty) {
            Type::F32 => Operand::Const(Constant::F32((f64::from_bits(*bits) as f32).to_bits())),
            Type::F64 => Operand::Const(Constant::F64(*bits)),
            _ => {
                return Err(format!(
                    "float literal still has type `{}`; expected f32 or f64 context",
                    expr.ty.display()
                ));
            }
        },
        ExprKind::Bool(value) => Operand::Const(Constant::Bool(*value)),
        ExprKind::String(value) => Operand::Const(Constant::String(value.clone())),
        ExprKind::StructTypeLiteral(_) => {
            return Err("compile-time-only struct type literal reached MIR lowering".to_string());
        }
        ExprKind::StructValueLiteral(_) | ExprKind::ArrayValueLiteral(_) => {
            return Err("aggregate expression reached simple operand lowering".to_string());
        }
        ExprKind::ProtocolObject { .. } | ExprKind::ProtocolMethod { .. } => {
            return Err("dynamic protocol expression reached simple operand lowering".to_string());
        }
        ExprKind::TagValueLiteral { .. }
        | ExprKind::OptionNone
        | ExprKind::OptionSome(_)
        | ExprKind::ErrorUnionErr(_)
        | ExprKind::ErrorUnionOk(_) => {
            return Err("variant expression reached simple operand lowering".to_string());
        }
        ExprKind::Try(_)
        | ExprKind::OrElse(_, _)
        | ExprKind::Logical(..)
        | ExprKind::Catch { .. } => {
            return Err("control-flow expression reached simple operand lowering".to_string());
        }
        ExprKind::Name(name) => Operand::Copy(Place {
            local: local_id_for_name(local_ids, name)?,
            projections: PlaceProjections::new(),
        }),
        ExprKind::InferredMember(name) => {
            return Err(format!(
                "compile-time-only inferred member `.{name}` reached MIR lowering"
            ));
        }
        ExprKind::Builtin(kind) => {
            return Err(format!(
                "compile-time-only builtin `@{}` reached MIR lowering",
                kind.name()
            ));
        }
        ExprKind::AddressOf(_) => {
            return Err("address-of expression reached simple operand lowering".to_string());
        }
        ExprKind::Not(_) => {
            return Err("not expression reached simple operand lowering".to_string());
        }
        ExprKind::SliceIndex(_, _) => {
            return Err("slice index reached simple operand lowering".to_string());
        }
        ExprKind::SliceRange { .. } => {
            return Err("slice range reached simple operand lowering".to_string());
        }
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            place.projections.push(Projection::Deref);
            Operand::Copy(place)
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            let index = field_projection_index(&base.ty, field, struct_info)?;
            place.projections.push(Projection::Field(index));
            Operand::Copy(place)
        }
        ExprKind::Call(_, _) => return Err("call reached simple operand lowering".to_string()),
        ExprKind::Binary(_, _, _) => {
            return Err("binary expression reached simple operand lowering".to_string());
        }
        ExprKind::Compare(_, _, _) => {
            return Err("comparison reached simple operand lowering".to_string());
        }
    })
}

pub(super) fn contextual_operand_type(expr: &Expr, expected_ty: Option<&Type>) -> Type {
    match (&expr.ty, expected_ty) {
        (Type::ConstFloat, Some(Type::F32)) => Type::F32,
        (Type::ConstFloat, Some(Type::F64)) => Type::F64,
        _ => expr.ty.clone(),
    }
}

pub(super) fn lower_compare_op(op: SemaCompareOp) -> (CompareOp, bool) {
    match op {
        SemaCompareOp::Lt => (CompareOp::Lt, false),
        SemaCompareOp::Le => (CompareOp::Le, false),
        SemaCompareOp::Gt => (CompareOp::Lt, true),
        SemaCompareOp::Ge => (CompareOp::Le, true),
        SemaCompareOp::Eq => (CompareOp::Eq, false),
        SemaCompareOp::FloatLt => (CompareOp::FloatLt, false),
        SemaCompareOp::FloatLe => (CompareOp::FloatLe, false),
        SemaCompareOp::FloatGt => (CompareOp::FloatLt, true),
        SemaCompareOp::FloatGe => (CompareOp::FloatLe, true),
        SemaCompareOp::FloatEq => (CompareOp::FloatEq, false),
    }
}

pub(super) fn compare_operand_type(lhs: &Expr, rhs: &Expr) -> Type {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        Type::ConstInt
    } else if lhs.ty == Type::ConstFloat && rhs.ty == Type::ConstFloat {
        Type::F64
    } else if lhs.ty == Type::ConstInt || lhs.ty == Type::ConstFloat {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    }
}

pub(super) fn constant_from_expr(expr: &Expr) -> Option<Constant> {
    constant_from_expr_with_hint(expr, None)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "semantic analysis has already verified that contextual f32 constants are representable"
)]
pub(super) fn constant_from_expr_with_hint(
    expr: &Expr,
    expected_ty: Option<&Type>,
) -> Option<Constant> {
    if matches!(
        expr.resolved_to.as_ref().map(|resolved| &resolved.kind),
        Some(ysa_sema::ResolvedKind::Local)
    ) {
        return None;
    }

    if let Some(ysa_sema::Value::Float(bits)) = &expr.const_value {
        let ty = contextual_operand_type(expr, expected_ty);
        return match ty {
            Type::F32 => Some(Constant::F32((f64::from_bits(*bits) as f32).to_bits())),
            Type::F64 => Some(Constant::F64(*bits)),
            _ => None,
        };
    }

    expr.const_value.as_ref().and_then(constant_from_sema_value)
}

pub(super) fn constant_from_sema_value(value: &ysa_sema::Value) -> Option<Constant> {
    match value {
        ysa_sema::Value::Int(value) => Some(Constant::Int(*value)),
        ysa_sema::Value::Bool(value) => Some(Constant::Bool(*value)),
        ysa_sema::Value::String(value) => Some(Constant::String(value.clone())),
        ysa_sema::Value::Null(ty) => Some(Constant::Null(ty.clone())),
        ysa_sema::Value::ProcRef { .. }
        | ysa_sema::Value::Float(_)
        | ysa_sema::Value::Struct(_)
        | ysa_sema::Value::Array(_)
        | ysa_sema::Value::Variant { .. }
        | ysa_sema::Value::OptionNone
        | ysa_sema::Value::OptionSome(_)
        | ysa_sema::Value::Abi(_)
        | ysa_sema::Value::MemoryOrder(_)
        | ysa_sema::Value::Builtin(_)
        | ysa_sema::Value::Type(_)
        | ysa_sema::Value::ExternProc { .. }
        | ysa_sema::Value::ExternGcMode(_)
        | ysa_sema::Value::RecursionContract(_)
        | ysa_sema::Value::ExternCallbackBinding(_) => None,
    }
}
