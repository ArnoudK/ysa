//! Typed integer operations use the same evaluator as MIR execution.

use super::{VmExit, VmResult};
use crate::comptime::{
    ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, Diagnostic, Span, VmEffect,
};
use crate::{BinaryOp, CompareOp, Type, integer};

impl ComptimeVm<'_, '_> {
    pub(super) fn eval_integer_cast(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let [target, value] = args else {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    format!("@{builtin}"),
                    "2 arguments",
                    Some(span),
                ));
            return Err(VmExit::Abort);
        };
        let target = self.eval_expr(target, frame, effects)?;
        let value = self.eval_expr(value, frame, effects)?;
        let (ComptimeValue::Type(target), ComptimeValue::Int { value, ty }) = (target, value)
        else {
            self.diagnostics.push(Diagnostic::compile_error(
                "compile-time integer cast requires a type and an integer value",
                Some(span),
            ));
            return Err(VmExit::Abort);
        };
        let value = if builtin == "truncate" {
            integer::truncate(&target, &ty, value)
        } else {
            integer::cast(&target, &ty, value)
        }
        .map_err(|error| self.integer_error(error, &target, span))?;
        Ok(ComptimeValue::Int { value, ty: target })
    }
    pub(super) fn integer_operands(
        &mut self,
        lhs: ComptimeValue,
        rhs: ComptimeValue,
        span: Span,
    ) -> VmResult<(i64, i64, Type)> {
        let (
            ComptimeValue::Int {
                value: lhs,
                ty: lhs_ty,
            },
            ComptimeValue::Int {
                value: rhs,
                ty: rhs_ty,
            },
        ) = (lhs, rhs)
        else {
            self.diagnostics.push(Diagnostic::compile_error(
                "compile-time integer operation requires two integers",
                Some(span),
            ));
            return Err(VmExit::Abort);
        };
        let ty = if lhs_ty == Type::ConstInt {
            rhs_ty.clone()
        } else {
            lhs_ty.clone()
        };
        if (lhs_ty != ty && lhs_ty != Type::ConstInt) || (rhs_ty != ty && rhs_ty != Type::ConstInt)
        {
            self.diagnostics.push(Diagnostic::compile_error(
                "compile-time integer operands have different types",
                Some(span),
            ));
            return Err(VmExit::Abort);
        }
        let lhs = integer::cast(&ty, &lhs_ty, lhs)
            .map_err(|error| self.integer_error(error, &ty, span))?;
        let rhs = integer::cast(&ty, &rhs_ty, rhs)
            .map_err(|error| self.integer_error(error, &ty, span))?;
        Ok((lhs, rhs, ty))
    }

    pub(super) fn eval_integer_binary(
        &mut self,
        lhs: ComptimeValue,
        op: BinaryOp,
        rhs: ComptimeValue,
        span: Span,
    ) -> VmResult<ComptimeValue> {
        let (lhs, rhs, ty) = self.integer_operands(lhs, rhs, span)?;
        let value = integer::binary(&ty, op, lhs, rhs)
            .map_err(|error| self.integer_error(error, &ty, span))?;
        Ok(ComptimeValue::Int { value, ty })
    }

    pub(super) fn eval_compare_values(
        &mut self,
        lhs: ComptimeValue,
        op: CompareOp,
        rhs: ComptimeValue,
        span: Span,
    ) -> VmResult<ComptimeValue> {
        if matches!(
            (&lhs, &rhs),
            (ComptimeValue::Int { .. }, ComptimeValue::Int { .. })
        ) {
            let (lhs, rhs, ty) = self.integer_operands(lhs, rhs, span)?;
            return integer::compare(&ty, op, lhs, rhs)
                .map(ComptimeValue::Bool)
                .map_err(|error| self.integer_error(error, &ty, span));
        }
        if op == CompareOp::Eq {
            return self.compare_eq(&lhs, &rhs, span);
        }
        self.diagnostics.push(Diagnostic::compile_error(
            "compile-time ordered comparison requires two integers",
            Some(span),
        ));
        Err(VmExit::Abort)
    }

    pub(super) fn integer_error(
        &mut self,
        error: integer::IntegerError,
        ty: &Type,
        span: Span,
    ) -> VmExit {
        let message = match error {
            integer::IntegerError::Overflow => format!(
                "compile-time integer operation overflows `{}`",
                ty.display()
            ),
            integer::IntegerError::DivideByZero => {
                "compile-time integer division or remainder by zero".to_string()
            }
            integer::IntegerError::InvalidShift { count, width } => {
                format!("shift count `{count}` is outside the valid range `0..{width}`")
            }
            integer::IntegerError::InvalidOperation => {
                "invalid compile-time integer operation".to_string()
            }
        };
        self.diagnostics
            .push(Diagnostic::compile_error(message, Some(span)));
        VmExit::Abort
    }
}
