use ysa_diagnostics::Span;
use ysa_mir::{AtomicRmwOp, MirModule, Operand, Rvalue};
use ysa_sema::Type;

use crate::eval::eval_operand;
use crate::eval::rvalue::invalid_rvalue_category;
use crate::{
    place::{assign_pointer, coerce_runtime_value, eval_pointer},
    state::RuntimeState,
    types::{RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeValue},
};

pub(super) fn eval_atomic_rvalue(
    module: &MirModule,
    value: &Rvalue,
    frame: RuntimeFrameId,
    state: &mut RuntimeState,
) -> Result<RuntimeValue, RuntimeError> {
    let source_path = state.source_path(module, frame).map(str::to_owned);
    let span = Some(value.source().span);
    match value {
        Rvalue::AtomicInit {
            value: initial, ty, ..
        } => {
            let Type::Atomic(inner) = ty else {
                return Err(invalid_rvalue_category(
                    module,
                    value,
                    "atomic initialization",
                ));
            };
            let value = eval_operand(module, initial, frame, state)?;
            coerce_runtime_value(value, inner, source_path, span)
        }
        Rvalue::AtomicLoad { pointer, .. } => {
            let pointer =
                eval_atomic_pointer(module, pointer, frame, state, source_path.clone(), span)?;
            eval_pointer(module, &pointer, state, source_path, span)
        }
        Rvalue::AtomicStore {
            pointer,
            value: new_value,
            ty,
            ..
        } => {
            let pointer =
                eval_atomic_pointer(module, pointer, frame, state, source_path.clone(), span)?;
            let new_value = eval_operand(module, new_value, frame, state)?;
            let new_value = coerce_runtime_value(new_value, ty, source_path.clone(), span)?;
            assign_pointer(module, &pointer, new_value, state, source_path, span)?;
            Ok(RuntimeValue::Unit)
        }
        Rvalue::AtomicRmw {
            pointer,
            op,
            value: operand,
            ty,
            ..
        } => {
            let pointer =
                eval_atomic_pointer(module, pointer, frame, state, source_path.clone(), span)?;
            let previous = eval_pointer(module, &pointer, state, source_path.clone(), span)?;
            let operand = eval_operand(module, operand, frame, state)?;
            let operand = coerce_runtime_value(operand, ty, source_path.clone(), span)?;
            let next = eval_atomic_rmw(*op, &previous, &operand).ok_or_else(|| {
                RuntimeError::message(
                    format!(
                        "atomic {op:?} cannot operate on `{}`",
                        super::display_type(ty)
                    ),
                    source_path.clone(),
                    span,
                )
            })?;
            assign_pointer(module, &pointer, next, state, source_path, span)?;
            Ok(previous)
        }
        Rvalue::AtomicCompareExchange {
            pointer,
            expected,
            desired,
            ty,
            ..
        } => {
            let pointer =
                eval_atomic_pointer(module, pointer, frame, state, source_path.clone(), span)?;
            let previous = eval_pointer(module, &pointer, state, source_path.clone(), span)?;
            let expected = coerce_runtime_value(
                eval_operand(module, expected, frame, state)?,
                ty,
                source_path.clone(),
                span,
            )?;
            if previous == expected {
                let desired = coerce_runtime_value(
                    eval_operand(module, desired, frame, state)?,
                    ty,
                    source_path.clone(),
                    span,
                )?;
                assign_pointer(module, &pointer, desired, state, source_path, span)?;
            }
            Ok(previous)
        }
        _ => Err(invalid_rvalue_category(module, value, "atomic")),
    }
}

fn eval_atomic_pointer(
    module: &MirModule,
    operand: &Operand,
    frame: RuntimeFrameId,
    state: &RuntimeState,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<RuntimePointer, RuntimeError> {
    match eval_operand(module, operand, frame, state)? {
        RuntimeValue::Pointer(pointer) => Ok(pointer),
        _ => Err(RuntimeError::message(
            "atomic operation requires a pointer",
            source_path,
            span,
        )),
    }
}

fn eval_atomic_rmw(
    op: AtomicRmwOp,
    previous: &RuntimeValue,
    operand: &RuntimeValue,
) -> Option<RuntimeValue> {
    match (op, previous, operand) {
        (AtomicRmwOp::Exchange, _, operand) => Some(operand.clone()),
        (AtomicRmwOp::Add, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
            Some(RuntimeValue::Int(lhs.wrapping_add(*rhs)))
        }
        (AtomicRmwOp::Sub, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
            Some(RuntimeValue::Int(lhs.wrapping_sub(*rhs)))
        }
        (AtomicRmwOp::And, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
            Some(RuntimeValue::Int(lhs & rhs))
        }
        (AtomicRmwOp::Or, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
            Some(RuntimeValue::Int(lhs | rhs))
        }
        (AtomicRmwOp::Xor, RuntimeValue::Int(lhs), RuntimeValue::Int(rhs)) => {
            Some(RuntimeValue::Int(lhs ^ rhs))
        }
        (AtomicRmwOp::And, RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => {
            Some(RuntimeValue::Bool(*lhs && *rhs))
        }
        (AtomicRmwOp::Or, RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => {
            Some(RuntimeValue::Bool(*lhs || *rhs))
        }
        (AtomicRmwOp::Xor, RuntimeValue::Bool(lhs), RuntimeValue::Bool(rhs)) => {
            Some(RuntimeValue::Bool(*lhs ^ *rhs))
        }
        _ => None,
    }
}
