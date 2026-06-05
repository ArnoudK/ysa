use super::patterns::match_is_exhaustive;
use super::*;

pub(crate) fn is_compile_time_only_type(ty: &Type) -> bool {
    match ty {
        Type::Type
        | Type::Abi
        | Type::Target
        | Type::TargetKind
        | Type::TargetArch
        | Type::TargetOs
        | Type::Link
        | Type::LinkSet
        | Type::Module(_) => true,
        Type::Option(inner) => is_compile_time_only_type(inner),
        Type::ErrorUnion { error, payload } => {
            is_compile_time_only_type(error) || is_compile_time_only_type(payload)
        }
        _ => false,
    }
}

pub(crate) fn proc_is_runtime_lowerable(head: &ProcHead) -> bool {
    !head.comptime
        && head
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && !is_compile_time_only_type(&head.return_type)
}

pub(crate) fn current_proc_return_type<'a>(
    current_proc_decl_id: DeclId,
    heads: &'a [&'a DeclHead],
) -> &'a Type {
    heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) if proc.decl_id == current_proc_decl_id => Some(&proc.return_type),
            _ => None,
        })
        .unwrap_or(&Type::Unknown)
}

pub(crate) fn current_proc_error_type<'a>(
    current_proc_decl_id: DeclId,
    heads: &'a [&'a DeclHead],
) -> Option<&'a Type> {
    match current_proc_return_type(current_proc_decl_id, heads) {
        Type::ErrorUnion { error, .. } => Some(error.as_ref()),
        _ => None,
    }
}

pub(crate) fn current_proc_is_runtime_lowerable(
    current_proc_decl_id: DeclId,
    heads: &[&DeclHead],
) -> bool {
    heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) if proc.decl_id == current_proc_decl_id => {
                Some(proc_is_runtime_lowerable(proc))
            }
            _ => None,
        })
        .unwrap_or(true)
}

pub(crate) fn lower_binary_op(op: syntax::BinaryOpSyntax) -> Option<BinaryOp> {
    Some(match op {
        syntax::BinaryOpSyntax::Eq
        | syntax::BinaryOpSyntax::Lt
        | syntax::BinaryOpSyntax::Le
        | syntax::BinaryOpSyntax::Gt
        | syntax::BinaryOpSyntax::Ge
        | syntax::BinaryOpSyntax::FloatEq
        | syntax::BinaryOpSyntax::FloatLt
        | syntax::BinaryOpSyntax::FloatLe
        | syntax::BinaryOpSyntax::FloatGt
        | syntax::BinaryOpSyntax::FloatGe => return None,
        syntax::BinaryOpSyntax::Add => BinaryOp::Add,
        syntax::BinaryOpSyntax::Sub => BinaryOp::Sub,
        syntax::BinaryOpSyntax::Mul => BinaryOp::Mul,
        syntax::BinaryOpSyntax::Div => BinaryOp::Div,
        syntax::BinaryOpSyntax::Rem => BinaryOp::Rem,
        syntax::BinaryOpSyntax::FloatAdd => BinaryOp::FloatAdd,
        syntax::BinaryOpSyntax::FloatSub => BinaryOp::FloatSub,
        syntax::BinaryOpSyntax::FloatMul => BinaryOp::FloatMul,
        syntax::BinaryOpSyntax::FloatDiv => BinaryOp::FloatDiv,
        syntax::BinaryOpSyntax::FloatRem => BinaryOp::FloatRem,
        syntax::BinaryOpSyntax::AddWrap => BinaryOp::AddWrap,
        syntax::BinaryOpSyntax::SubWrap => BinaryOp::SubWrap,
        syntax::BinaryOpSyntax::MulWrap => BinaryOp::MulWrap,
        syntax::BinaryOpSyntax::BitAnd => BinaryOp::BitAnd,
        syntax::BinaryOpSyntax::BitOr => BinaryOp::BitOr,
        syntax::BinaryOpSyntax::BitXor => BinaryOp::BitXor,
        syntax::BinaryOpSyntax::BitShl => BinaryOp::BitShl,
        syntax::BinaryOpSyntax::BitShr => BinaryOp::BitShr,
        syntax::BinaryOpSyntax::BitRotL => BinaryOp::BitRotL,
        syntax::BinaryOpSyntax::BitRotR => BinaryOp::BitRotR,
    })
}

pub(crate) fn lower_compare_op(op: syntax::BinaryOpSyntax) -> Option<CompareOp> {
    match op {
        syntax::BinaryOpSyntax::Lt => Some(CompareOp::Lt),
        syntax::BinaryOpSyntax::Le => Some(CompareOp::Le),
        syntax::BinaryOpSyntax::Eq => Some(CompareOp::Eq),
        syntax::BinaryOpSyntax::FloatLt => Some(CompareOp::FloatLt),
        syntax::BinaryOpSyntax::FloatLe => Some(CompareOp::FloatLe),
        syntax::BinaryOpSyntax::FloatEq => Some(CompareOp::FloatEq),
        _ => None,
    }
}

pub(crate) fn analyze_binary_expr(
    lhs: &Expr,
    op: BinaryOp,
    rhs: &Expr,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>) {
    let Some(common_ty) = resolve_binary_type(lhs, rhs, op, diagnostics, span) else {
        return (Type::Unknown, None);
    };

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), Type::ConstInt) => {
            eval_const_int_binary(*left, op, *right, diagnostics, span).map(Value::Int)
        }
        _ => None,
    };

    (common_ty, const_value)
}

pub(crate) fn analyze_compare_expr(
    lhs: &Expr,
    op: CompareOp,
    rhs: &Expr,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>) {
    let Some(common_ty) = resolve_compare_type(lhs, rhs, op, diagnostics, span) else {
        return (Type::Unknown, None);
    };

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), ty) if is_integer_like(ty) => {
            Some(Value::Bool(match op {
                CompareOp::Lt => left < right,
                CompareOp::Le => left <= right,
                CompareOp::Eq => left == right,
                CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq => {
                    unreachable!("float comparison op accepted for integer operands")
                }
            }))
        }
        (Some(Value::Float(left)), Some(Value::Float(right)), ty)
            if matches!(ty, Type::F32 | Type::F64 | Type::ConstFloat) =>
        {
            let left = f64::from_bits(*left);
            let right = f64::from_bits(*right);
            Some(Value::Bool(match op {
                CompareOp::FloatLt => left < right,
                CompareOp::FloatLe => left <= right,
                CompareOp::FloatEq => left == right,
                CompareOp::Lt | CompareOp::Le | CompareOp::Eq => {
                    unreachable!("integer comparison op accepted for float operands")
                }
            }))
        }
        (Some(Value::Bool(left)), Some(Value::Bool(right)), Type::Bool) => {
            Some(Value::Bool(match op {
                CompareOp::Eq => left == right,
                CompareOp::Lt
                | CompareOp::Le
                | CompareOp::FloatLt
                | CompareOp::FloatLe
                | CompareOp::FloatEq => {
                    diagnostics.push(Diagnostic::error(
                        "ordered comparison operators require numeric operands",
                        Some(span),
                    ));
                    return (Type::Bool, None);
                }
            }))
        }
        _ => None,
    };

    (Type::Bool, const_value)
}

pub(crate) fn resolve_binary_type(
    lhs: &Expr,
    rhs: &Expr,
    op: BinaryOp,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<Type> {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt && !is_float_op(op) {
        return Some(Type::ConstInt);
    }
    if lhs.ty == Type::ConstFloat && rhs.ty == Type::ConstFloat && is_float_op(op) {
        return Some(Type::F64);
    }

    let result_ty = if lhs.ty == Type::ConstInt || lhs.ty == Type::ConstFloat {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    };

    if matches!(result_ty, Type::Unknown | Type::ConstInt | Type::ConstFloat) {
        if is_float_op(op) && result_ty == Type::ConstInt {
            diagnostics.push(Diagnostic::error(
                "float operators require floating-point operands; use integer operators for integers",
                Some(span),
            ));
            return None;
        }
        if !is_float_op(op) && result_ty == Type::ConstFloat {
            diagnostics.push(Diagnostic::error(
                "integer arithmetic operators require integer operands; use dot-suffixed operators for floats",
                Some(span),
            ));
            return None;
        }
        diagnostics.push(Diagnostic::error(
            "operator operands could not be typed",
            Some(span),
        ));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "operator operands `{}` and `{}` are not compatible",
                lhs.ty.display(),
                rhs.ty.display()
            ),
            Some(span),
        ));
        return None;
    }

    if is_float_op(op) {
        if !is_float_like(&result_ty) {
            diagnostics.push(Diagnostic::error(
                "float operators require floating-point operands; use integer operators for integers",
                Some(span),
            ));
            return None;
        }
    } else if is_wrapping_op(op) || is_bitwise_op(op) {
        if !is_integer_like(&result_ty) {
            diagnostics.push(Diagnostic::error(
                "wrapping and bitwise operators require integer operands",
                Some(span),
            ));
            return None;
        }
    } else if !is_integer_like(&result_ty) {
        diagnostics.push(Diagnostic::error(
            "integer arithmetic operators require integer operands; use dot-suffixed operators for floats",
            Some(span),
        ));
        return None;
    }

    Some(result_ty)
}

pub(crate) fn resolve_compare_type(
    lhs: &Expr,
    rhs: &Expr,
    op: CompareOp,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<Type> {
    let float_compare = is_float_compare_op(op);
    let result_ty = if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt && !float_compare {
        Type::ConstInt
    } else if lhs.ty == Type::ConstFloat && rhs.ty == Type::ConstFloat && float_compare {
        Type::F64
    } else if lhs.ty == Type::ConstInt || lhs.ty == Type::ConstFloat {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    };

    if matches!(result_ty, Type::Unknown | Type::ConstInt | Type::ConstFloat)
        && !(lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt)
        && !(lhs.ty == Type::ConstFloat && rhs.ty == Type::ConstFloat)
    {
        diagnostics.push(Diagnostic::error(
            "comparison operands could not be typed",
            Some(span),
        ));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "comparison operands `{}` and `{}` are not compatible",
                lhs.ty.display(),
                rhs.ty.display()
            ),
            Some(span),
        ));
        return None;
    }

    if float_compare {
        if !is_float_like(&result_ty) {
            diagnostics.push(Diagnostic::error(
                "float comparison operators require floating-point operands",
                Some(span),
            ));
            return None;
        }
    } else if is_float_like(&result_ty) {
        diagnostics.push(Diagnostic::error(
            "plain comparison operators do not compare floats; use dot-suffixed comparisons",
            Some(span),
        ));
        return None;
    } else if !(is_integer_like(&result_ty) || result_ty == Type::Bool) {
        diagnostics.push(Diagnostic::error(
            "comparison operators require integer operands or bool equality",
            Some(span),
        ));
        return None;
    }

    Some(result_ty)
}

pub(crate) fn eval_const_int_binary(
    lhs: i64,
    op: BinaryOp,
    rhs: i64,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<i64> {
    match op {
        BinaryOp::Add => lhs.checked_add(rhs),
        BinaryOp::Sub => lhs.checked_sub(rhs),
        BinaryOp::Mul => lhs.checked_mul(rhs),
        BinaryOp::Div => {
            if rhs == 0 {
                diagnostics.push(Diagnostic::error(
                    "divide by zero in compile-time constant",
                    Some(span),
                ));
                None
            } else {
                lhs.checked_div(rhs)
            }
        }
        BinaryOp::Rem => {
            if rhs == 0 {
                diagnostics.push(Diagnostic::error(
                    "modulo by zero in compile-time constant",
                    Some(span),
                ));
                None
            } else {
                lhs.checked_rem(rhs)
            }
        }
        BinaryOp::FloatAdd
        | BinaryOp::FloatSub
        | BinaryOp::FloatMul
        | BinaryOp::FloatDiv
        | BinaryOp::FloatRem => {
            diagnostics.push(Diagnostic::error(
                "float operation cannot be evaluated as an integer constant",
                Some(span),
            ));
            None
        }
        BinaryOp::AddWrap => Some(lhs.wrapping_add(rhs)),
        BinaryOp::SubWrap => Some(lhs.wrapping_sub(rhs)),
        BinaryOp::MulWrap => Some(lhs.wrapping_mul(rhs)),
        BinaryOp::BitAnd => Some(lhs & rhs),
        BinaryOp::BitOr => Some(lhs | rhs),
        BinaryOp::BitXor => Some(lhs ^ rhs),
        BinaryOp::BitShl => u32::try_from(rhs).ok().map(|rhs| lhs.wrapping_shl(rhs)),
        BinaryOp::BitShr => u32::try_from(rhs).ok().map(|rhs| lhs.wrapping_shr(rhs)),
        BinaryOp::BitRotL => u32::try_from(rhs).ok().map(|rhs| lhs.rotate_left(rhs)),
        BinaryOp::BitRotR => u32::try_from(rhs).ok().map(|rhs| lhs.rotate_right(rhs)),
    }
    .or_else(|| {
        diagnostics.push(Diagnostic::error(
            "compile-time integer operation overflowed or was invalid",
            Some(span),
        ));
        None
    })
}

pub(crate) fn is_wrapping_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::AddWrap | BinaryOp::SubWrap | BinaryOp::MulWrap
    )
}

pub(crate) fn is_bitwise_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::BitShl
            | BinaryOp::BitShr
            | BinaryOp::BitRotL
            | BinaryOp::BitRotR
    )
}

pub(crate) fn is_float_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::FloatAdd
            | BinaryOp::FloatSub
            | BinaryOp::FloatMul
            | BinaryOp::FloatDiv
            | BinaryOp::FloatRem
    )
}

pub(crate) fn is_float_compare_op(op: CompareOp) -> bool {
    matches!(
        op,
        CompareOp::FloatLt | CompareOp::FloatLe | CompareOp::FloatEq
    )
}

pub(crate) fn is_integer_like(ty: &Type) -> bool {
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
            | Type::ConstInt
    )
}

pub(crate) fn is_float_like(ty: &Type) -> bool {
    matches!(ty, Type::ConstFloat | Type::F32 | Type::F64)
}

pub(crate) fn types_compatible_with_value(
    expected: &Type,
    actual: &Type,
    const_value: Option<&Value>,
) -> bool {
    if expected == actual {
        return true;
    }

    match (expected, actual, const_value) {
        (
            Type::Proc {
                params: expected_params,
                return_type: expected_return,
            },
            Type::Proc {
                params: actual_params,
                return_type: actual_return,
            },
            _,
        ) => {
            expected_params.len() == actual_params.len()
                && expected_params
                    .iter()
                    .zip(actual_params.iter())
                    .all(|(expected, actual)| {
                        types_compatible_with_value(&expected.ty, &actual.ty, None)
                    })
                && types_compatible_with_value(expected_return, actual_return, None)
        }
        (Type::Option(expected_inner), Type::Option(actual_inner), const_value) => {
            match const_value {
                Some(Value::OptionNone) => true,
                Some(Value::OptionSome(inner_value)) => {
                    types_compatible_with_value(expected_inner, actual_inner, Some(inner_value))
                }
                _ => {
                    matches!(actual_inner.as_ref(), Type::Unknown)
                        || types_compatible_with_value(expected_inner, actual_inner, None)
                }
            }
        }
        (
            Type::Slice {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
            _,
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_policies_compatible(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::UnknownArray {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
            _,
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_policies_compatible(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        (
            Type::FixedArray {
                element: expected_element,
                len: expected_len,
            },
            Type::FixedArray {
                element: actual_element,
                len: actual_len,
            },
            Some(Value::Array(values)),
        ) => {
            expected_len == actual_len
                && values.len() as u64 == *actual_len
                && values.iter().all(|value| {
                    types_compatible_with_value(expected_element, actual_element, Some(value))
                })
        }
        (
            Type::FixedArray {
                element: expected_element,
                len: expected_len,
            },
            Type::FixedArray {
                element: actual_element,
                len: actual_len,
            },
            _,
        ) => {
            expected_len == actual_len
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        (
            Type::Pointer {
                pointee: expected_pointee,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Pointer {
                pointee: actual_pointee,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
            _,
        ) => {
            (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_policies_compatible(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_pointee, actual_pointee, None)
        }
        (
            Type::ErrorUnion {
                error: expected_error,
                payload: expected_payload,
            },
            Type::ErrorUnion {
                error: actual_error,
                payload: actual_payload,
            },
            _,
        ) => {
            types_compatible_with_value(expected_error, actual_error, None)
                && types_compatible_with_value(expected_payload, actual_payload, None)
        }
        (Type::ErrorUnion { error, payload }, actual, _) => {
            types_compatible_with_value(payload, actual, const_value)
                || types_compatible_with_value(error, actual, const_value)
        }
        (target, Type::ConstInt, Some(Value::Int(value))) => can_coerce_const_int(*value, target),
        (target, Type::ConstFloat, Some(Value::Float(value))) => {
            can_coerce_const_float(*value, target)
        }
        _ => false,
    }
}

pub(crate) fn allocator_policies_compatible(
    expected: Option<AllocatorKind>,
    actual: Option<AllocatorKind>,
) -> bool {
    expected == actual || (expected.is_none() && actual.is_some())
}

pub(crate) fn nullable_to_nonnullable_message(
    expected: &Type,
    actual: &Type,
    fallback: String,
) -> String {
    match actual {
        Type::Option(inner)
            if !matches!(expected, Type::Option(_) | Type::Unknown)
                && (types_compatible_with_value(expected, inner, None)
                    || matches!(inner.as_ref(), Type::Unknown)) =>
        {
            format!(
                "Expected `{}`. Found nullable `{}` instead. Handle `?T` with `match` first.",
                expected.display(),
                actual.display()
            )
        }
        _ => fallback,
    }
}

pub(crate) fn error_union_message(expected: &Type, actual: &Type, fallback: String) -> String {
    match actual {
        Type::ErrorUnion { payload, .. }
            if !matches!(expected, Type::ErrorUnion { .. } | Type::Unknown)
                && (types_compatible_with_value(expected, payload, None)
                    || matches!(payload.as_ref(), Type::Unknown)) =>
        {
            format!(
                "Expected `{}`. Found `{}` instead. Handle the error union with `try`, `catch`, or `match`.",
                expected.display(),
                actual.display()
            )
        }
        _ => fallback,
    }
}

pub(crate) fn block_guarantees_give_or_return(block: &Block, struct_table: &StructTable) -> bool {
    let Some(last) = block.statements.last() else {
        return false;
    };
    statement_guarantees_give_or_return(last, struct_table)
}

pub(crate) fn statement_guarantees_give_or_return(
    statement: &Stmt,
    struct_table: &StructTable,
) -> bool {
    match statement {
        Stmt::Give { .. } | Stmt::Return { .. } => true,
        Stmt::Match { value, arms, .. } => {
            match_is_exhaustive(&value.ty, arms, struct_table)
                && arms
                    .iter()
                    .all(|arm| block_guarantees_give_or_return(&arm.block, struct_table))
        }
        _ => false,
    }
}

pub(crate) fn wrap_expr_for_expected_type(expr: &Expr, expected: &Type) -> Option<Expr> {
    let Type::ErrorUnion { error, payload } = expected else {
        return None;
    };
    let kind = if types_compatible_with_value(payload, &expr.ty, expr.const_value.as_ref()) {
        ExprKind::ErrorUnionOk(Box::new(expr.clone()))
    } else if types_compatible_with_value(error, &expr.ty, expr.const_value.as_ref()) {
        ExprKind::ErrorUnionErr(Box::new(expr.clone()))
    } else {
        return None;
    };
    Some(Expr {
        expr_id: expr.expr_id,
        span: expr.span,
        kind,
        ty: expected.clone(),
        const_value: None,
        resolved_to: None,
    })
}

pub(crate) fn can_coerce_const_int(value: i64, target: &Type) -> bool {
    match target {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 => true,
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 => u64::try_from(value).is_ok(),
        Type::F32 | Type::F64 => true,
        _ => false,
    }
}

pub(crate) fn can_coerce_const_float(value: u64, target: &Type) -> bool {
    let value = f64::from_bits(value);
    match target {
        Type::F32 => (value as f32).is_finite(),
        Type::F64 => value.is_finite(),
        _ => false,
    }
}

pub(crate) fn resolve_for_range_type(
    start: &Expr,
    end: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Type {
    let ty = match (&start.ty, &end.ty) {
        (Type::Unknown, _) | (_, Type::Unknown) => Type::Unknown,
        (Type::ConstInt, Type::ConstInt) => Type::I64,
        (Type::ConstInt, other) => other.clone(),
        (other, Type::ConstInt) => other.clone(),
        (lhs, rhs) if lhs == rhs => lhs.clone(),
        _ => {
            diagnostics.push(Diagnostic::error(
                format!(
                    "`for` range bounds `{}` and `{}` are not compatible",
                    start.ty.display(),
                    end.ty.display()
                ),
                Some(span),
            ));
            Type::Unknown
        }
    };

    if ty != Type::Unknown && !is_integer_like(&ty) {
        diagnostics.push(Diagnostic::error(
            format!(
                "`for` ranges require integer bounds, got `{}`",
                ty.display()
            ),
            Some(span),
        ));
        return Type::Unknown;
    }

    if ty != Type::Unknown
        && (!types_compatible_with_value(&ty, &start.ty, start.const_value.as_ref())
            || !types_compatible_with_value(&ty, &end.ty, end.const_value.as_ref()))
    {
        diagnostics.push(Diagnostic::error(
            format!(
                "`for` range bounds `{}` and `{}` are not compatible with `{}`",
                start.ty.display(),
                end.ty.display(),
                ty.display()
            ),
            Some(span),
        ));
        return Type::Unknown;
    }

    ty
}

pub(crate) fn lower_type(ty: &syntax::TypeSyntax) -> Type {
    match ty {
        syntax::TypeSyntax::Builtin { kind, .. } => match kind {
            syntax::BuiltinTypeSyntax::Type => Type::Type,
            syntax::BuiltinTypeSyntax::Allocator => Type::Allocator,
            syntax::BuiltinTypeSyntax::Gc => Type::Gc,
            syntax::BuiltinTypeSyntax::Abi => Type::Abi,
            syntax::BuiltinTypeSyntax::Target => Type::Target,
            syntax::BuiltinTypeSyntax::TargetKind => Type::TargetKind,
            syntax::BuiltinTypeSyntax::TargetArch => Type::TargetArch,
            syntax::BuiltinTypeSyntax::TargetOs => Type::TargetOs,
            syntax::BuiltinTypeSyntax::Link => Type::Link,
            syntax::BuiltinTypeSyntax::LinkSet => Type::LinkSet,
            syntax::BuiltinTypeSyntax::Bool => Type::Bool,
            syntax::BuiltinTypeSyntax::I8 => Type::I8,
            syntax::BuiltinTypeSyntax::I16 => Type::I16,
            syntax::BuiltinTypeSyntax::I32 => Type::I32,
            syntax::BuiltinTypeSyntax::I64 => Type::I64,
            syntax::BuiltinTypeSyntax::U8 => Type::U8,
            syntax::BuiltinTypeSyntax::U16 => Type::U16,
            syntax::BuiltinTypeSyntax::U32 => Type::U32,
            syntax::BuiltinTypeSyntax::U64 => Type::U64,
            syntax::BuiltinTypeSyntax::F32 => Type::F32,
            syntax::BuiltinTypeSyntax::F64 => Type::F64,
            syntax::BuiltinTypeSyntax::String => Type::String,
            syntax::BuiltinTypeSyntax::Unit => Type::Unit,
        },
        syntax::TypeSyntax::Named { name, .. } if name == "type" => Type::Type,
        syntax::TypeSyntax::Named { name, .. } if name == "Allocator" => Type::Allocator,
        syntax::TypeSyntax::Named { name, .. } if name == "GC" => Type::Gc,
        syntax::TypeSyntax::Named { name, .. } if name == "Abi" => Type::Abi,
        syntax::TypeSyntax::Named { name, .. } if name == "Target" => Type::Target,
        syntax::TypeSyntax::Named { name, .. } if name == "TargetKind" => Type::TargetKind,
        syntax::TypeSyntax::Named { name, .. } if name == "TargetArch" => Type::TargetArch,
        syntax::TypeSyntax::Named { name, .. } if name == "TargetOs" => Type::TargetOs,
        syntax::TypeSyntax::Named { name, .. } if name == "Link" => Type::Link,
        syntax::TypeSyntax::Named { name, .. } if name == "LinkSet" => Type::LinkSet,
        syntax::TypeSyntax::Named { name, .. } if name == "bool" => Type::Bool,
        syntax::TypeSyntax::Named { name, .. } if name == "i8" => Type::I8,
        syntax::TypeSyntax::Named { name, .. } if name == "i16" => Type::I16,
        syntax::TypeSyntax::Named { name, .. } if name == "i32" => Type::I32,
        syntax::TypeSyntax::Named { name, .. } if name == "i64" => Type::I64,
        syntax::TypeSyntax::Named { name, .. } if name == "u8" => Type::U8,
        syntax::TypeSyntax::Named { name, .. } if name == "u16" => Type::U16,
        syntax::TypeSyntax::Named { name, .. } if name == "u32" => Type::U32,
        syntax::TypeSyntax::Named { name, .. } if name == "u64" => Type::U64,
        syntax::TypeSyntax::Named { name, .. } if name == "f32" => Type::F32,
        syntax::TypeSyntax::Named { name, .. } if name == "f64" => Type::F64,
        syntax::TypeSyntax::Named { name, .. } if name == "string" => Type::String,
        syntax::TypeSyntax::Named { name, .. } if name == "void" => Type::Unit,
        syntax::TypeSyntax::Named { name, .. } => {
            Type::Aggregate(AggregateType::unresolved(name.clone()))
        }
        syntax::TypeSyntax::Path { segments, .. } => Type::Aggregate(AggregateType::unresolved(
            segments
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
        )),
        syntax::TypeSyntax::Call { .. } => {
            Type::Aggregate(AggregateType::unresolved(format_type_syntax(ty)))
        }
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => {
            lower_builtin_type_syntax(&builtin.kind, args)
        }
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Type::Slice {
            element: Arc::new(lower_type(element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone())))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone()))),
        },
        syntax::TypeSyntax::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Type::UnknownArray {
            element: Arc::new(lower_type(element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone())))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone()))),
        },
        syntax::TypeSyntax::FixedArray { element, len, .. } => Type::FixedArray {
            element: Arc::new(lower_type(element)),
            len: *len,
        },
        syntax::TypeSyntax::Option { inner, .. } => Type::Option(Arc::new(lower_type(inner))),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Type::ErrorUnion {
            error: Arc::new(lower_type(error)),
            payload: Arc::new(lower_type(payload)),
        },
        syntax::TypeSyntax::Pointer {
            pointee,
            mutable,
            allocator,
            ..
        } => Type::Pointer {
            pointee: Arc::new(lower_type(pointee)),
            mutable: *mutable,
            gc_managed: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone())))
                .is_some_and(|allocator| matches!(allocator, AllocatorKind::Gc)),
            allocator: allocator
                .as_deref()
                .and_then(|expr| allocator_kind_from_type_expr(&Some(expr.clone()))),
        },
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => Type::Proc {
            params: params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.name.clone(),
                    ty: lower_type(&param.ty),
                })
                .collect(),
            return_type: Arc::new(
                return_type
                    .as_ref()
                    .map(|ty| lower_type(ty))
                    .unwrap_or(Type::Unit),
            ),
        },
    }
}

pub fn format_type_syntax(ty: &syntax::TypeSyntax) -> String {
    match ty {
        syntax::TypeSyntax::Builtin { kind, .. } => kind.name().to_string(),
        syntax::TypeSyntax::Named { name, .. } => name.clone(),
        syntax::TypeSyntax::Path { segments, .. } => segments
            .iter()
            .map(|segment| segment.name.as_str())
            .collect::<Vec<_>>()
            .join("."),
        syntax::TypeSyntax::Call { callee, args, .. } => format!(
            "{}({})",
            callee
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => format!(
            "@{}({})",
            builtin.name,
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => {
            let prefix = if *zero_terminated { "[:0]" } else { "[]" };
            let mutability = if *mutable { "mut " } else { "" };
            if let Some(allocator) = allocator {
                format!(
                    "{prefix}({}){mutability}{}",
                    format_comptime_arg_syntax(allocator),
                    format_type_syntax(element)
                )
            } else {
                format!("{prefix}{mutability}{}", format_type_syntax(element))
            }
        }
        syntax::TypeSyntax::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => {
            let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
            let mutability = if *mutable { "mut " } else { "" };
            if let Some(allocator) = allocator {
                format!(
                    "{prefix}({}){mutability}{}",
                    format_comptime_arg_syntax(allocator),
                    format_type_syntax(element)
                )
            } else {
                format!("{prefix}{mutability}{}", format_type_syntax(element))
            }
        }
        syntax::TypeSyntax::FixedArray { element, len, .. } => {
            format!("[{len}]{}", format_type_syntax(element))
        }
        syntax::TypeSyntax::Option { inner, .. } => format!("?{}", format_type_syntax(inner)),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
            format!(
                "{}!{}",
                format_type_syntax(error),
                format_type_syntax(payload)
            )
        }
        syntax::TypeSyntax::Pointer {
            pointee,
            mutable,
            allocator,
            ..
        } => {
            if *mutable {
                if let Some(allocator) = allocator {
                    format!(
                        "^mut ({}){}",
                        format_comptime_arg_syntax(allocator),
                        format_type_syntax(pointee)
                    )
                } else {
                    format!("^mut {}", format_type_syntax(pointee))
                }
            } else if let Some(allocator) = allocator {
                format!(
                    "^({}){}",
                    format_comptime_arg_syntax(allocator),
                    format_type_syntax(pointee)
                )
            } else {
                format!("^{}", format_type_syntax(pointee))
            }
        }
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => format!(
            "proc({}) {}",
            params
                .iter()
                .map(|param| format!("{}: {}", param.name, format_type_syntax(&param.ty)))
                .collect::<Vec<_>>()
                .join(", "),
            return_type
                .as_ref()
                .map(|ty| format_type_syntax(ty))
                .unwrap_or_else(|| "void".to_string())
        ),
    }
}
