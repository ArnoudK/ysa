use ysa_diagnostics::Span;
use ysa_mir::FunctionId;

use crate::types::{RuntimeError, RuntimeFrameId, RuntimeValue};

pub(crate) type RuntimeLocals = Vec<Option<RuntimeValue>>;

pub(crate) struct RuntimeFrame {
    id: RuntimeFrameId,
    pub(crate) locals: RuntimeLocals,
    pub(crate) function: FunctionId,
    pub(crate) current_span: Option<Span>,
}

#[derive(Default)]
pub(crate) struct RuntimeState {
    frames: Vec<RuntimeFrame>,
    next_frame_generation: u64,
}

impl RuntimeState {
    pub(crate) fn frames(&self) -> &[RuntimeFrame] {
        &self.frames
    }

    pub(crate) fn push_frame(
        &mut self,
        locals: RuntimeLocals,
        function: FunctionId,
    ) -> Result<RuntimeFrameId, RuntimeError> {
        let index = u32::try_from(self.frames.len()).map_err(|_| {
            RuntimeError::message(
                "runtime call stack exceeds the supported u32 frame index space",
                None,
                None,
            )
        })?;
        let generation = self.next_frame_generation;
        self.next_frame_generation =
            self.next_frame_generation.checked_add(1).ok_or_else(|| {
                RuntimeError::message("runtime frame generation space exhausted", None, None)
            })?;
        let id = RuntimeFrameId { index, generation };
        self.frames.push(RuntimeFrame {
            id,
            locals,
            function,
            current_span: None,
        });
        Ok(id)
    }

    pub(crate) fn frame(&self, id: RuntimeFrameId) -> Option<&RuntimeFrame> {
        self.frames
            .get(id.index as usize)
            .filter(|frame| frame.id == id)
    }

    pub(crate) fn frame_mut(&mut self, id: RuntimeFrameId) -> Option<&mut RuntimeFrame> {
        self.frames
            .get_mut(id.index as usize)
            .filter(|frame| frame.id == id)
    }

    pub(crate) fn pop_frame(&mut self, id: RuntimeFrameId) -> Option<RuntimeFrame> {
        (self.frames.last().map(|frame| frame.id) == Some(id))
            .then(|| self.frames.pop())
            .flatten()
    }
}
