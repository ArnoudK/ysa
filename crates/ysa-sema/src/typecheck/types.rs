use super::patterns::match_is_exhaustive;
use super::{
    AggregateType, Arc, BinaryOp, Block, CompareOp, Diagnostic, Expr, ExprKind, ParamMode,
    ProcHead, ProcTypeParam, Span, Stmt, StructTable, Type, TypeMismatchGuidance, Value,
    format_comptime_arg_syntax, lower_builtin_type_syntax, syntax,
};

pub(crate) fn proc_is_runtime_lowerable(head: &ProcHead) -> bool {
    !head.comptime
        && head
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && !head.return_type.is_compile_time_only()
}

pub(crate) fn current_proc_error_type(current_proc: Option<&ProcHead>) -> Option<&Type> {
    match &current_proc?.return_type {
        Type::ErrorUnion { error, .. } => Some(error.as_ref()),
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

    if matches!(op, BinaryOp::BitShl | BinaryOp::BitShr)
        && common_ty != Type::ConstInt
        && let Some(Value::Int(count)) = rhs.const_value.as_ref()
        && let Some(width) = integer_bit_width(&common_ty)
        && (*count < 0 || u64::try_from(*count).map_or(true, |count| count >= u64::from(width)))
    {
        diagnostics.push(Diagnostic::invalid_shift_count(*count, width, Some(span)));
        return (Type::Unknown, None);
    }

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), ty) if is_integer_like(ty) => {
            eval_const_int_binary(ty, *left, op, *right, diagnostics, span).map(Value::Int)
        }
        (Some(Value::Int(left)), Some(Value::Int(right)), Type::Flags { .. }) => {
            eval_const_int_binary(&Type::ConstInt, *left, op, *right, diagnostics, span)
                .map(Value::Int)
        }
        _ => None,
    };

    (common_ty, const_value)
}

#[expect(
    clippy::float_cmp,
    reason = "YSA floating-point equality follows exact IEEE equality semantics"
)]
pub(crate) fn analyze_compare_expr(
    lhs: &Expr,
    op: CompareOp,
    rhs: &Expr,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>) {
    // A comparison is `bool` even when its operands are invalid, so one bad
    // comparison reports only its own error, not a non-exhaustive match.
    let Some(common_ty) = resolve_compare_type(lhs, rhs, op, diagnostics, span) else {
        return (Type::Bool, None);
    };

    let const_value = match (&lhs.const_value, &rhs.const_value, &common_ty) {
        (Some(Value::Int(left)), Some(Value::Int(right)), ty) if is_integer_like(ty) => {
            crate::integer::compare(ty, op, *left, *right)
                .ok()
                .map(Value::Bool)
        }
        (Some(Value::Int(left)), Some(Value::Int(right)), Type::Flags { .. }) => {
            Some(Value::Bool(match op {
                CompareOp::Lt => left < right,
                CompareOp::Le => left <= right,
                CompareOp::Gt => left > right,
                CompareOp::Ge => left >= right,
                CompareOp::Eq => left == right,
                CompareOp::FloatLt
                | CompareOp::FloatLe
                | CompareOp::FloatGt
                | CompareOp::FloatGe
                | CompareOp::FloatEq => {
                    diagnostics.push(Diagnostic::float_comparison_requires_float(Some(span)));
                    return (Type::Bool, None);
                }
            }))
        }
        (
            Some(Value::Float(left)),
            Some(Value::Float(right)),
            Type::F32 | Type::F64 | Type::ConstFloat,
        ) => {
            let left = f64::from_bits(*left);
            let right = f64::from_bits(*right);
            Some(Value::Bool(match op {
                CompareOp::FloatLt => left < right,
                CompareOp::FloatLe => left <= right,
                CompareOp::FloatGt => left > right,
                CompareOp::FloatGe => left >= right,
                CompareOp::FloatEq => left == right,
                CompareOp::Lt | CompareOp::Le | CompareOp::Gt | CompareOp::Ge | CompareOp::Eq => {
                    diagnostics.push(Diagnostic::plain_comparison_does_not_compare_floats(Some(
                        span,
                    )));
                    return (Type::Bool, None);
                }
            }))
        }
        (Some(Value::Bool(left)), Some(Value::Bool(right)), Type::Bool) => {
            Some(Value::Bool(match op {
                CompareOp::Eq => left == right,
                CompareOp::Lt
                | CompareOp::Le
                | CompareOp::Gt
                | CompareOp::Ge
                | CompareOp::FloatLt
                | CompareOp::FloatLe
                | CompareOp::FloatGt
                | CompareOp::FloatGe
                | CompareOp::FloatEq => {
                    diagnostics.push(Diagnostic::ordered_comparison_requires_numeric(Some(span)));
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
    if matches!(lhs.ty, Type::Flags { .. }) || matches!(rhs.ty, Type::Flags { .. }) {
        if lhs.ty != rhs.ty {
            diagnostics.push(Diagnostic::operator_operands_incompatible(
                lhs.ty.display(),
                rhs.ty.display(),
                Some(span),
            ));
            return None;
        }
        if matches!(op, BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor) {
            return Some(lhs.ty.clone());
        }
        diagnostics.push(Diagnostic::invalid_flags(
            format!(
                "flags `{}` supports only bAnd, bOr, and bXor",
                lhs.ty.display()
            ),
            Some(span),
        ));
        return None;
    }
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
            diagnostics.push(Diagnostic::float_operator_requires_float(Some(span)));
            return None;
        }
        if !is_float_op(op) && result_ty == Type::ConstFloat {
            diagnostics.push(Diagnostic::integer_arithmetic_requires_integer(Some(span)));
            return None;
        }
        diagnostics.push(Diagnostic::operator_operands_untyped(Some(span)));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::operator_operands_incompatible(
            lhs.ty.display(),
            rhs.ty.display(),
            Some(span),
        ));
        return None;
    }

    if is_float_op(op) {
        if !is_float_like(&result_ty) {
            diagnostics.push(Diagnostic::float_operator_requires_float(Some(span)));
            return None;
        }
    } else if is_wrapping_op(op) || is_saturating_op(op) || is_bitwise_op(op) {
        if !is_integer_like(&result_ty) {
            diagnostics.push(Diagnostic::wrapping_or_bitwise_requires_integer(Some(span)));
            return None;
        }
    } else if !is_integer_like(&result_ty) {
        diagnostics.push(Diagnostic::integer_arithmetic_requires_integer(Some(span)));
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
    if matches!(lhs.ty, Type::Pointer { .. } | Type::UnknownArray { .. })
        && lhs.ty == rhs.ty
        && op == CompareOp::Eq
    {
        return Some(lhs.ty.clone());
    }
    if matches!(lhs.ty, Type::Flags { .. }) || matches!(rhs.ty, Type::Flags { .. }) {
        if lhs.ty != rhs.ty {
            diagnostics.push(Diagnostic::comparison_operands_incompatible(
                lhs.ty.display(),
                rhs.ty.display(),
                Some(span),
            ));
            return None;
        }
        if op == CompareOp::Eq {
            return Some(lhs.ty.clone());
        }
        diagnostics.push(Diagnostic::invalid_flags(
            "flags support equality comparison only",
            Some(span),
        ));
        return None;
    }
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
        diagnostics.push(Diagnostic::comparison_operands_untyped(Some(span)));
        return None;
    }

    if !types_compatible_with_value(&result_ty, &lhs.ty, lhs.const_value.as_ref())
        || !types_compatible_with_value(&result_ty, &rhs.ty, rhs.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::comparison_operands_incompatible(
            lhs.ty.display(),
            rhs.ty.display(),
            Some(span),
        ));
        return None;
    }

    if float_compare {
        if !is_float_like(&result_ty) {
            diagnostics.push(Diagnostic::float_comparison_requires_float(Some(span)));
            return None;
        }
    } else if is_float_like(&result_ty) {
        diagnostics.push(Diagnostic::plain_comparison_does_not_compare_floats(Some(
            span,
        )));
        return None;
    } else if !(is_integer_like(&result_ty) || result_ty == Type::Bool) {
        diagnostics.push(Diagnostic::comparison_requires_integer_or_bool(Some(span)));
        return None;
    }

    Some(result_ty)
}

pub(crate) fn eval_const_int_binary(
    ty: &Type,
    lhs: i64,
    op: BinaryOp,
    rhs: i64,
    diagnostics: &mut Vec<Diagnostic>,
    span: Span,
) -> Option<i64> {
    match crate::integer::binary(ty, op, lhs, rhs) {
        Ok(value) => Some(value),
        Err(error) => {
            let diagnostic = match error {
                crate::integer::IntegerError::DivideByZero if op == BinaryOp::Rem => {
                    Diagnostic::const_int_modulo_by_zero(Some(span))
                }
                crate::integer::IntegerError::DivideByZero => {
                    Diagnostic::const_int_divide_by_zero(Some(span))
                }
                crate::integer::IntegerError::InvalidOperation => {
                    Diagnostic::float_operation_in_const_int(Some(span))
                }
                crate::integer::IntegerError::Overflow
                | crate::integer::IntegerError::InvalidShift { .. } => {
                    Diagnostic::const_int_operation_overflow_or_invalid(Some(span))
                }
            };
            diagnostics.push(diagnostic);
            None
        }
    }
}

pub(crate) fn is_wrapping_op(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::AddWrap | BinaryOp::SubWrap | BinaryOp::MulWrap
    )
}

pub(crate) fn is_saturating_op(op: BinaryOp) -> bool {
    matches!(op, BinaryOp::AddSat | BinaryOp::SubSat | BinaryOp::MulSat)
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
        CompareOp::FloatLt
            | CompareOp::FloatLe
            | CompareOp::FloatGt
            | CompareOp::FloatGe
            | CompareOp::FloatEq
    )
}

pub(crate) fn is_integer_like(ty: &Type) -> bool {
    crate::integer::layout(ty).is_some()
}

pub(crate) fn integer_bit_width(ty: &Type) -> Option<u32> {
    crate::integer::layout(ty).map(|(bits, _)| bits)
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
    if representation_compatible(expected, actual) {
        return true;
    }
    if let Some(compatible) = fixed_array_compatibility(expected, actual, const_value) {
        return compatible;
    }

    match (expected, actual, const_value) {
        (Type::Option(expected_inner), Type::Option(actual_inner), const_value) => {
            match const_value {
                Some(Value::OptionNone) => true,
                Some(Value::OptionSome(inner_value)) => {
                    constant_element_compatible(expected_inner, actual_inner, inner_value)
                }
                _ => representation_compatible(expected_inner, actual_inner),
            }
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

fn fixed_array_compatibility(
    expected: &Type,
    actual: &Type,
    const_value: Option<&Value>,
) -> Option<bool> {
    let (
        Type::FixedArray {
            element: expected_element,
            len: expected_len,
        },
        Type::FixedArray {
            element: actual_element,
            len: actual_len,
        },
    ) = (expected, actual)
    else {
        return None;
    };
    if expected_len != actual_len {
        return Some(false);
    }
    Some(match const_value {
        Some(Value::Array(values)) => {
            values.len() as u64 == *actual_len
                && values.iter().all(|value| {
                    constant_element_compatible(expected_element, actual_element, value)
                })
        }
        _ => expected_element == actual_element,
    })
}

// This relation permits only representation-preserving value conversions. A conversion
// beneath storage indirection must preserve the complete element type, including mutability.
pub(super) fn representation_compatible(expected: &Type, actual: &Type) -> bool {
    if expected == actual {
        return true;
    }
    if let (Some(expected), Some(actual)) = (sequence_parts(expected), sequence_parts(actual)) {
        return expected.0 == actual.0
            && expected.1 == actual.1
            && expected.2 == actual.2
            && (!expected.3 || actual.3);
    }
    match (expected, actual) {
        (
            Type::Pointer {
                pointee: expected,
                mutable: expected_mutable,
            },
            Type::Pointer {
                pointee: actual,
                mutable: actual_mutable,
            },
        ) => (!*expected_mutable || *actual_mutable) && expected == actual,
        (
            Type::Proc {
                params: expected_params,
                return_type: expected_return,
            },
            Type::Proc {
                params: actual_params,
                return_type: actual_return,
            },
        ) => {
            expected_params.len() == actual_params.len()
                && expected_params
                    .iter()
                    .zip(actual_params.iter())
                    .all(|(expected, actual)| representation_compatible(&actual.ty, &expected.ty))
                && representation_compatible(expected_return, actual_return)
        }
        _ => false,
    }
}

fn constant_element_compatible(expected: &Type, actual: &Type, value: &Value) -> bool {
    representation_compatible(expected, actual)
        || fixed_array_compatibility(expected, actual, Some(value)) == Some(true)
        || match (actual, value) {
            (Type::ConstInt, Value::Int(value)) => can_coerce_const_int(*value, expected),
            (Type::ConstFloat, Value::Float(value)) => can_coerce_const_float(*value, expected),
            _ => false,
        }
}

type SequenceParts<'a> = (u8, &'a Type, bool, bool);

fn sequence_parts(ty: &Type) -> Option<SequenceParts<'_>> {
    match ty {
        Type::Slice {
            element,
            zero_terminated,
            mutable,
        } => Some((0, element, *zero_terminated, *mutable)),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
        } => Some((1, element, *zero_terminated, *mutable)),
        _ => None,
    }
}

pub(crate) fn type_mismatch_guidance(
    expected: &Type,
    actual: &Type,
    value: Option<&Value>,
) -> Option<TypeMismatchGuidance> {
    if let Some(value) = value
        && let Some(guidance) = integer_out_of_range(expected, actual, value)
    {
        return Some(guidance);
    }
    match actual {
        Type::Option(inner)
            if !matches!(expected, Type::Option(_) | Type::Unknown)
                && (types_compatible_with_value(expected, inner, None)
                    || matches!(inner.as_ref(), Type::Unknown)) =>
        {
            Some(TypeMismatchGuidance::MatchNullable)
        }
        Type::ErrorUnion { payload, .. }
            if !matches!(expected, Type::ErrorUnion { .. } | Type::Unknown)
                && (types_compatible_with_value(expected, payload, None)
                    || matches!(payload.as_ref(), Type::Unknown)) =>
        {
            Some(TypeMismatchGuidance::HandleErrorUnion)
        }
        Type::ConstInt if matches!(expected, Type::F32 | Type::F64) => {
            Some(TypeMismatchGuidance::FloatLiteral)
        }
        _ => None,
    }
}

/// Finds an integer constant, alone or as an element of an array literal,
/// that lies outside the expected integer type.
fn integer_out_of_range(
    expected: &Type,
    actual: &Type,
    value: &Value,
) -> Option<TypeMismatchGuidance> {
    match (actual, value) {
        (Type::ConstInt, Value::Int(value)) => {
            let (width, signed) = crate::integer::layout(expected)?;
            let value = crate::integer::magnitude(actual, *value).ok()?;
            let (min, max) = crate::integer::bounds(width, signed);
            let ty = crate::integer::name(expected)?;
            (!(min..=max).contains(&value)).then_some(TypeMismatchGuidance::IntegerOutOfRange {
                value,
                ty,
                min,
                max,
            })
        }
        (
            Type::FixedArray {
                element: actual_element,
                ..
            },
            Value::Array(values),
        ) => {
            let (Type::FixedArray { element, .. } | Type::Slice { element, .. }) = expected else {
                return None;
            };
            values
                .iter()
                .find_map(|value| integer_out_of_range(element, actual_element, value))
        }
        _ => None,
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

pub(crate) fn block_guarantees_exit(block: &Block, struct_table: &StructTable) -> bool {
    block
        .statements
        .last()
        .is_some_and(|statement| statement_guarantees_exit(statement, struct_table))
}

pub(crate) fn statement_guarantees_exit(statement: &Stmt, struct_table: &StructTable) -> bool {
    match statement {
        Stmt::Return { .. } | Stmt::Break { .. } | Stmt::Continue { .. } | Stmt::Give { .. } => {
            true
        }
        Stmt::Match { value, arms, .. } => {
            match_is_exhaustive(&value.ty, arms, struct_table)
                && arms
                    .iter()
                    .all(|arm| block_guarantees_exit(&arm.block, struct_table))
        }
        Stmt::While(while_stmt) => {
            matches!(while_stmt.condition.kind, ExprKind::Bool(true))
                && !block_breaks_loop(
                    &while_stmt.body,
                    while_stmt.label.as_ref().map(|(name, _)| name.as_str()),
                    false,
                )
        }
        Stmt::Asm(asm) => asm.noreturn,
        Stmt::Bind { .. }
        | Stmt::Assign { .. }
        | Stmt::For(_)
        | Stmt::Defer { .. }
        | Stmt::Discard(_)
        | Stmt::Expr(_) => false,
    }
}

/// Whether a `break` in `block` leaves the loop whose body it is. That loop
/// is named `label`, and `nested` says `block` sits inside another loop within
/// it, where only a `break` naming `label` still leaves it. A `catch` block
/// cannot break a loop, and a `defer` block owns its jumps, so neither is
/// searched.
fn block_breaks_loop(block: &Block, label: Option<&str>, nested: bool) -> bool {
    block.statements.iter().any(|statement| match statement {
        Stmt::Break { label: None, .. } => !nested,
        Stmt::Break {
            label: Some((name, _)),
            ..
        } => label == Some(name.as_str()),
        Stmt::Match { arms, .. } => arms
            .iter()
            .any(|arm| block_breaks_loop(&arm.block, label, nested)),
        Stmt::While(inner) => block_breaks_loop(&inner.body, label, true),
        Stmt::For(inner) => block_breaks_loop(&inner.body, label, true),
        Stmt::Asm(_)
        | Stmt::Defer { .. }
        | Stmt::Bind { .. }
        | Stmt::Assign { .. }
        | Stmt::Continue { .. }
        | Stmt::Give { .. }
        | Stmt::Return { .. }
        | Stmt::Discard(_)
        | Stmt::Expr(_) => false,
    })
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

/// An untyped integer converts only to an integer type that holds it; a float
/// needs a float literal or `@floatFromInt`.
pub(crate) fn can_coerce_const_int(value: i64, target: &Type) -> bool {
    crate::integer::cast(target, &Type::ConstInt, value).is_ok()
}

pub(crate) fn can_coerce_const_float(value: u64, target: &Type) -> bool {
    let value = f64::from_bits(value);
    match target {
        Type::F32 => {
            value.is_finite() && (f64::from(f32::MIN)..=f64::from(f32::MAX)).contains(&value)
        }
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
        (Type::ConstInt, other) | (other, Type::ConstInt) => other.clone(),
        (lhs, rhs) if lhs == rhs => lhs.clone(),
        _ => {
            diagnostics.push(Diagnostic::for_range_bounds_incompatible(
                start.ty.display(),
                end.ty.display(),
                Some(span),
            ));
            Type::Unknown
        }
    };

    if ty != Type::Unknown && !is_integer_like(&ty) {
        diagnostics.push(Diagnostic::for_range_requires_integer_bounds(
            ty.display(),
            Some(span),
        ));
        return Type::Unknown;
    }

    if ty != Type::Unknown
        && (!types_compatible_with_value(&ty, &start.ty, start.const_value.as_ref())
            || !types_compatible_with_value(&ty, &end.ty, end.const_value.as_ref()))
    {
        diagnostics.push(Diagnostic::for_range_bounds_incompatible_with_type(
            start.ty.display(),
            end.ty.display(),
            ty.display(),
            Some(span),
        ));
        return Type::Unknown;
    }

    ty
}

pub(crate) fn lower_type(ty: &syntax::TypeSyntax) -> Type {
    match ty {
        syntax::TypeSyntax::Resolved { binding, .. } => Type::Aggregate(binding.as_ref().into()),
        syntax::TypeSyntax::Invalid { .. } => Type::Unknown,
        syntax::TypeSyntax::Builtin { kind, .. } => lower_builtin_type(kind),
        syntax::TypeSyntax::Named { name, .. } => lower_named_type(name),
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
            zero_terminated,
            mutable,
            ..
        } => Type::Slice {
            element: Arc::new(lower_type(element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        },
        syntax::TypeSyntax::UnknownArray {
            element,
            zero_terminated,
            mutable,
            ..
        } => Type::UnknownArray {
            element: Arc::new(lower_type(element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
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
            pointee, mutable, ..
        } => Type::Pointer {
            pointee: Arc::new(lower_type(pointee)),
            mutable: *mutable,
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
            return_type: Arc::new(return_type.as_ref().map_or(Type::Unit, |ty| lower_type(ty))),
        },
    }
}

pub(super) fn lower_builtin_type(kind: &syntax::BuiltinTypeSyntax) -> Type {
    match kind {
        syntax::BuiltinTypeSyntax::Type => Type::Type,
        syntax::BuiltinTypeSyntax::Abi => Type::Abi,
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
        syntax::BuiltinTypeSyntax::USize => Type::USize,
        syntax::BuiltinTypeSyntax::ISize => Type::ISize,
        syntax::BuiltinTypeSyntax::F32 => Type::F32,
        syntax::BuiltinTypeSyntax::F64 => Type::F64,
        syntax::BuiltinTypeSyntax::String => Type::String,
        syntax::BuiltinTypeSyntax::Unit => Type::Unit,
    }
}

fn lower_named_type(name: &str) -> Type {
    syntax::BuiltinTypeSyntax::from_name(name).map_or_else(
        || Type::Aggregate(AggregateType::unresolved(name.to_string())),
        |kind| lower_builtin_type(&kind),
    )
}

/// Public format type syntax semantic operation.
pub fn format_type_syntax(ty: &syntax::TypeSyntax) -> String {
    match ty {
        syntax::TypeSyntax::Resolved { binding, .. } => binding.name.to_string(),
        syntax::TypeSyntax::Invalid { .. } => "<invalid>".to_string(),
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
            zero_terminated,
            mutable,
            ..
        } => format_sequence_type("[]", "[:0]", element, *zero_terminated, *mutable),
        syntax::TypeSyntax::UnknownArray {
            element,
            zero_terminated,
            mutable,
            ..
        } => format_sequence_type("[*]", "[*:0]", element, *zero_terminated, *mutable),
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
            pointee, mutable, ..
        } => format_pointer_type(pointee, *mutable),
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
                .map_or_else(|| "void".to_string(), |ty| format_type_syntax(ty))
        ),
    }
}

fn format_sequence_type(
    plain_prefix: &str,
    terminated_prefix: &str,
    element: &syntax::TypeSyntax,
    zero_terminated: bool,
    mutable: bool,
) -> String {
    let prefix = if zero_terminated {
        terminated_prefix
    } else {
        plain_prefix
    };
    let mutability = if mutable { "mut " } else { "" };
    format!("{prefix}{mutability}{}", format_type_syntax(element))
}

fn format_pointer_type(pointee: &syntax::TypeSyntax, mutable: bool) -> String {
    let mutability = if mutable { "mut " } else { "" };
    format!("^{mutability}{}", format_type_syntax(pointee))
}

#[cfg(test)]
#[path = "../tests/type_compatibility.rs"]
mod tests;
