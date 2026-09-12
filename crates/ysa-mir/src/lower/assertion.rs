use std::sync::Arc;

use super::{FunctionLowerer, LocalIds, MirLowerError, contextual_operand_type};
use crate::{
    AssertionCapture, AssertionInfo, BasicBlockId, Operand, Place, PlaceProjections, Rvalue,
    SourceInfo, Statement,
};
use ysa_diagnostics::assertion::ASSERT_CAPTURE_LIMIT;
use ysa_sema::{Expr, ExprKind, Type, Value};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_assertion(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        locals: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let condition = args
            .first()
            .ok_or_else(|| self.error(Some(expr.span), "@assert requires a condition"))?;
        if self.assertion_captures.is_some() {
            return Err(self.error(
                Some(expr.span),
                "an assertion cannot contain another assertion",
            ));
        }
        let start_block = *current;
        let start_index = self.blocks[start_block.0 as usize].statements.len();
        self.assertion_captures = Some(Vec::new());
        let result = self.lower_expr_operand(condition, current, locals);
        let captures = self
            .assertion_captures
            .take()
            .ok_or_else(|| self.error(Some(expr.span), "assertion capture state is missing"))?;
        let value = result?;
        // Initialize before the condition's branches, including when this assertion is in a loop.
        let initializers = captures
            .iter()
            .map(|capture| {
                let Operand::Copy(target) = &capture.snapshot else {
                    return Err(
                        self.error(Some(capture.span), "assertion snapshot must be a local")
                    );
                };
                Ok(Statement::Assign {
                    source: SourceInfo { span: capture.span },
                    target: target.clone(),
                    value: Rvalue::Variant {
                        source: SourceInfo { span: capture.span },
                        ty: Type::Option(Arc::new(capture.ty.clone())),
                        variant_index: 0,
                        payload: None,
                    },
                })
            })
            .collect::<Result<Vec<_>, MirLowerError>>()?;
        self.blocks[start_block.0 as usize]
            .statements
            .splice(start_index..start_index, initializers);
        Ok(Rvalue::Assert {
            source: SourceInfo { span: expr.span },
            condition: value,
            info: Box::new(AssertionInfo {
                condition_span: condition.span,
                report: None,
                message: args.get(1).and_then(|arg| match &arg.const_value {
                    Some(Value::String(s)) => Some(s.clone()),
                    _ => None,
                }),
                captures,
            }),
        })
    }

    pub(super) fn capture_assertion_operand(
        &mut self,
        expr: &Expr,
        expected_ty: Option<&Type>,
        operand: Operand,
        current: &mut BasicBlockId,
    ) -> Result<Operand, MirLowerError> {
        if self.assertion_captures.is_none()
            || !matches!(
                expr.kind,
                ExprKind::Name(_)
                    | ExprKind::Field(..)
                    | ExprKind::Deref(_)
                    | ExprKind::SliceIndex(..)
                    | ExprKind::Call(..)
            )
        {
            return Ok(operand);
        }
        let ty = contextual_operand_type(expr, expected_ty);
        if matches!(
            ty,
            Type::Type | Type::Unit | Type::Unknown | Type::Module(_)
        ) {
            return Ok(operand);
        }
        if self
            .assertion_captures
            .as_ref()
            .is_some_and(|values| values.len() == ASSERT_CAPTURE_LIMIT)
        {
            return Err(self.error(
                Some(expr.span),
                "@assert exceeds the limit of 64 captured expressions; split the condition",
            ));
        }
        let read = self.try_alloc_temp_local(ty.clone(), Some(expr.span))?;
        let snapshot_ty = Type::Option(Arc::new(ty.clone()));
        let snapshot = self.try_alloc_temp_local(snapshot_ty.clone(), Some(expr.span))?;
        let read = Place {
            local: read,
            projections: PlaceProjections::new(),
        };
        let snapshot = Place {
            local: snapshot,
            projections: PlaceProjections::new(),
        };
        let source = SourceInfo { span: expr.span };
        self.push_statement(
            *current,
            Statement::Assign {
                source,
                target: read.clone(),
                value: Rvalue::Use {
                    source,
                    ty: ty.clone(),
                    operand,
                },
            },
        );
        self.push_statement(
            *current,
            Statement::Assign {
                source,
                target: snapshot.clone(),
                value: Rvalue::Variant {
                    source,
                    ty: snapshot_ty,
                    variant_index: 1,
                    payload: Some(Operand::Copy(read.clone())),
                },
            },
        );
        if let Some(captures) = &mut self.assertion_captures {
            captures.push(AssertionCapture {
                span: expr.span,
                ty,
                snapshot: Operand::Copy(snapshot),
            });
        }
        Ok(Operand::Copy(read))
    }
}
