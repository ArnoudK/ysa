//! Short-circuit lowering for `and` / `or`.

use super::{
    BasicBlockId, Constant, Expr, FunctionLowerer, LocalIds, MirLowerError, Operand, Place,
    PlaceProjections, Rvalue, SourceInfo, Span, Statement, Terminator, Type,
};
use ysa_syntax::LogicalOpSyntax;

impl<'a> FunctionLowerer<'a, '_> {
    /// Lowers `lhs and rhs` / `lhs or rhs` as a branch on the left operand.
    ///
    /// The right operand is lowered into its own block, which runs only when the
    /// left operand does not decide the result: `false and _` is `false` and
    /// `true or _` is `true` without evaluating `_`.
    pub(super) fn lower_logical_operand(
        &mut self,
        span: Span,
        (lhs, op, rhs): (&'a Expr, LogicalOpSyntax, &'a Expr),
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Operand, MirLowerError> {
        let source = SourceInfo { span };
        let left = self.lower_expr_operand_as(lhs, Some(&Type::Bool), current, local_ids)?;
        let result = Place {
            local: self.try_alloc_temp_local(Type::Bool, Some(span))?,
            projections: PlaceProjections::new(),
        };
        let decided_block = self.try_alloc_block(Some(span))?;
        let rhs_block = self.try_alloc_block(Some(span))?;
        let join_block = self.try_alloc_block(Some(span))?;
        // The left value that decides the result without running the right operand.
        let deciding = match op {
            LogicalOpSyntax::And => false,
            LogicalOpSyntax::Or => true,
        };
        self.set_terminator(
            *current,
            Terminator::Switch {
                source,
                discr: left,
                arms: vec![(Constant::Bool(deciding), decided_block)],
                otherwise: Some(rhs_block),
            },
        )?;
        self.push_statement(
            decided_block,
            Statement::Assign {
                source,
                target: result.clone(),
                value: Rvalue::Use {
                    source,
                    ty: Type::Bool,
                    operand: Operand::Const(Constant::Bool(deciding)),
                },
            },
        );
        self.set_terminator(decided_block, Terminator::Goto { target: join_block })?;

        let mut rhs_current = rhs_block;
        let right =
            self.lower_expr_operand_as(rhs, Some(&Type::Bool), &mut rhs_current, local_ids)?;
        self.push_statement(
            rhs_current,
            Statement::Assign {
                source,
                target: result.clone(),
                value: Rvalue::Use {
                    source,
                    ty: Type::Bool,
                    operand: right,
                },
            },
        );
        if !self.is_terminated(rhs_current) {
            self.set_terminator(rhs_current, Terminator::Goto { target: join_block })?;
        }
        *current = join_block;
        Ok(Operand::Copy(result))
    }
}
