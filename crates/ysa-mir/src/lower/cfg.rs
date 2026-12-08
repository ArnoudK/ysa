use ysa_sema::Type;

use crate::{BasicBlockId, Local, LocalId, SourceInfo, Statement, Terminator};

use super::{BasicBlockDraft, FunctionLowerer};

impl FunctionLowerer<'_, '_> {
    pub(super) fn try_alloc_block(
        &mut self,
        span: Option<ysa_diagnostics::Span>,
    ) -> Result<BasicBlockId, super::MirLowerError> {
        let id = BasicBlockId(self.index_u32(self.blocks.len(), "MIR basic-block arena", span)?);
        self.blocks.push(BasicBlockDraft {
            statements: Vec::new(),
            terminator: None,
        });
        Ok(id)
    }

    pub(super) fn try_alloc_temp_local(
        &mut self,
        ty: Type,
        span: Option<ysa_diagnostics::Span>,
    ) -> Result<LocalId, super::MirLowerError> {
        let local_id = LocalId(self.index_u32(self.locals.len(), "MIR local arena", span)?);
        self.locals.push(Local {
            name: format!("tmp{}", local_id.0),
            definition_span: span,
            ty,
            mutable: false,
        });
        Ok(local_id)
    }

    pub(super) fn ensure_join_block(
        &mut self,
        join: &mut Option<BasicBlockId>,
        span: ysa_diagnostics::Span,
    ) -> Result<BasicBlockId, super::MirLowerError> {
        if let Some(join_block) = *join {
            return Ok(join_block);
        }
        let join_block = self.try_alloc_block(Some(span))?;
        *join = Some(join_block);
        Ok(join_block)
    }

    pub(super) fn push_statement(&mut self, block: BasicBlockId, statement: Statement) {
        self.blocks[block.0 as usize].statements.push(statement);
    }

    pub(super) fn set_terminator(
        &mut self,
        block: BasicBlockId,
        terminator: Terminator,
    ) -> Result<(), super::MirLowerError> {
        if self.is_terminated(block) {
            return Err(self.error(
                Some(self.definition_span),
                format!("basic block {} already has a terminator", block.0),
            ));
        }
        self.blocks[block.0 as usize].terminator = Some(terminator);
        Ok(())
    }

    /// Ends `block` with an unconditional edge to `target`, attributed to the
    /// source construct at `span`.
    pub(super) fn goto(
        &mut self,
        block: BasicBlockId,
        target: BasicBlockId,
        span: ysa_diagnostics::Span,
    ) -> Result<(), super::MirLowerError> {
        self.set_terminator(
            block,
            Terminator::Goto {
                source: SourceInfo { span },
                target,
            },
        )
    }

    pub(super) fn is_terminated(&self, block: BasicBlockId) -> bool {
        self.blocks[block.0 as usize].terminator.is_some()
    }

    /// Whether control can arrive at `block`: it is the entry block, or some
    /// terminator names it.
    pub(super) fn is_entered(&self, block: BasicBlockId) -> bool {
        block.0 == 0
            || self.blocks.iter().any(|draft| {
                let mut enters = false;
                if let Some(terminator) = &draft.terminator {
                    terminator.for_each_successor(|target| enters |= target == block);
                }
                enters
            })
    }
}
