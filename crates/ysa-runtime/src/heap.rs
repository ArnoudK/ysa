use ysa_sema::Type;

use std::collections::HashSet;

use ysa_diagnostics::Span;
use ysa_mir::{FunctionId, FunctionLiveness};
use ysa_sema::AllocatorKind;

use crate::types::{
    RuntimeAllocationId, RuntimeError, RuntimeFrameId, RuntimePointer, RuntimeValue,
};

pub(crate) type RuntimeLocals = Vec<Option<RuntimeValue>>;

pub(crate) struct RuntimeFrame {
    id: RuntimeFrameId,
    pub(crate) locals: RuntimeLocals,
    pub(crate) allocations: Vec<RuntimeAllocationId>,
    pub(crate) gc_enabled: bool,
    pub(crate) function: FunctionId,
    pub(crate) current_span: Option<Span>,
    live_locals: Vec<bool>,
}

#[derive(Default)]
pub(crate) struct RuntimeState {
    pub(crate) heap: RuntimeHeap,
    frames: Vec<RuntimeFrame>,
    next_frame_generation: u64,
    function_liveness: Vec<FunctionLiveness>,
}

impl RuntimeState {
    pub(crate) fn frames(&self) -> &[RuntimeFrame] {
        &self.frames
    }
    pub(crate) fn new(function_liveness: Vec<FunctionLiveness>) -> Self {
        Self {
            heap: RuntimeHeap::default(),
            frames: Vec::new(),
            next_frame_generation: 0,
            function_liveness,
        }
    }

    pub(crate) fn push_frame(
        &mut self,
        locals: RuntimeLocals,
        gc_enabled: bool,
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
            live_locals: vec![true; locals.len()],
            locals,
            allocations: Vec::new(),
            gc_enabled,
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

    pub(crate) fn current_frame_gc_enabled(&self) -> bool {
        self.frames.last().is_some_and(|frame| frame.gc_enabled)
    }

    pub(crate) fn set_frame_gc_enabled(
        &mut self,
        id: RuntimeFrameId,
        enabled: bool,
    ) -> Result<(), RuntimeError> {
        let frame = self
            .frame_mut(id)
            .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?;
        frame.gc_enabled = enabled;
        Ok(())
    }

    pub(crate) fn record_frame_allocation(
        &mut self,
        id: RuntimeFrameId,
        allocation: RuntimeAllocationId,
    ) -> Result<(), RuntimeError> {
        let frame = self.frame_mut(id).ok_or_else(|| {
            RuntimeError::message("runtime stack allocation requires a live frame", None, None)
        })?;
        frame.allocations.push(allocation);
        Ok(())
    }

    pub(crate) fn collect_garbage(&mut self) -> usize {
        self.heap.collect_garbage(&self.frames)
    }

    pub(crate) fn set_statement_liveness(
        &mut self,
        frame_id: RuntimeFrameId,
        block: usize,
        statement: usize,
    ) -> Result<(), RuntimeError> {
        let function = self
            .frame(frame_id)
            .map(|frame| frame.function)
            .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?;
        let live = self
            .function_liveness
            .get(function.0 as usize)
            .and_then(|liveness| liveness.before_statement(block, statement))
            .ok_or_else(|| {
                RuntimeError::message("runtime statement liveness is missing", None, None)
            })?;
        let frame = self
            .frames
            .get_mut(frame_id.index as usize)
            .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?;
        frame.live_locals.copy_from_slice(live);
        Ok(())
    }

    pub(crate) fn set_terminator_liveness(
        &mut self,
        frame_id: RuntimeFrameId,
        block: usize,
    ) -> Result<(), RuntimeError> {
        let function = self
            .frame(frame_id)
            .map(|frame| frame.function)
            .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?;
        let live = self
            .function_liveness
            .get(function.0 as usize)
            .and_then(|liveness| liveness.before_terminator(block))
            .ok_or_else(|| {
                RuntimeError::message("runtime terminator liveness is missing", None, None)
            })?;
        let frame = self
            .frames
            .get_mut(frame_id.index as usize)
            .ok_or_else(|| RuntimeError::message("runtime frame is no longer live", None, None))?;
        frame.live_locals.copy_from_slice(live);
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct RuntimeHeap {
    allocations: Vec<Option<RuntimeAllocation>>,
}

pub(crate) struct RuntimeAllocation {
    pub(crate) allocator: AllocatorKind,
    /// Declared element type, used to decode union member projections.
    pub(crate) element_type: Option<Type>,
    pub(crate) elements: Vec<RuntimeValue>,
}

impl RuntimeHeap {
    pub(crate) fn allocation(&self, id: RuntimeAllocationId) -> Option<&RuntimeAllocation> {
        let index = usize::try_from(id.0).ok()?;
        self.allocations.get(index)?.as_ref()
    }

    pub(crate) fn allocation_mut(
        &mut self,
        id: RuntimeAllocationId,
    ) -> Option<&mut RuntimeAllocation> {
        let index = usize::try_from(id.0).ok()?;
        self.allocations.get_mut(index)?.as_mut()
    }

    pub(crate) fn free_allocation(&mut self, id: RuntimeAllocationId) {
        let Ok(index) = usize::try_from(id.0) else {
            return;
        };
        if let Some(slot) = self.allocations.get_mut(index) {
            *slot = None;
        }
    }

    pub(crate) fn allocate(
        &mut self,
        allocator: AllocatorKind,
        elements: Vec<RuntimeValue>,
        element_type: Option<Type>,
    ) -> Option<RuntimeAllocationId> {
        let id = RuntimeAllocationId(u64::try_from(self.allocations.len()).ok()?);
        self.allocations.push(Some(RuntimeAllocation {
            allocator,
            element_type,
            elements,
        }));
        Some(id)
    }

    pub(crate) fn collect_garbage(&mut self, frames: &[RuntimeFrame]) -> usize {
        let mut reachable = HashSet::new();
        for frame in frames {
            for (value, live) in frame.locals.iter().zip(&frame.live_locals) {
                if *live && let Some(value) = value {
                    self.mark_value(value, &mut reachable);
                }
            }
        }
        let before = self.live_allocation_count();
        for (index, allocation) in self.allocations.iter_mut().enumerate() {
            let Some(record) = allocation else {
                continue;
            };
            let allocation_id = RuntimeAllocationId(index as u64);
            if matches!(record.allocator, AllocatorKind::Gc) && !reachable.contains(&allocation_id)
            {
                *allocation = None;
            }
        }
        before.saturating_sub(self.live_allocation_count())
    }

    pub(crate) fn free_c_allocation(
        &mut self,
        allocation: RuntimeAllocationId,
        source_path: Option<String>,
        span: Span,
    ) -> Result<(), RuntimeError> {
        let Some(record) = self.allocation(allocation) else {
            return Err(RuntimeError::message(
                "attempted to free an unknown allocation",
                source_path,
                Some(span),
            ));
        };
        if !matches!(record.allocator, AllocatorKind::C) {
            return Err(RuntimeError::message(
                "attempted to free a non-`.c_alloc` allocation",
                source_path,
                Some(span),
            ));
        }
        self.free_allocation(allocation);
        Ok(())
    }

    pub(crate) fn clone_elements_for_realloc(
        &self,
        allocation: RuntimeAllocationId,
        allocator: AllocatorKind,
        source_path: Option<String>,
        span: Span,
    ) -> Result<Vec<RuntimeValue>, RuntimeError> {
        let Some(record) = self.allocation(allocation) else {
            return Err(RuntimeError::message(
                "attempted to realloc an unknown allocation",
                source_path,
                Some(span),
            ));
        };
        if record.allocator != allocator {
            return Err(RuntimeError::message(
                format!(
                    "attempted to realloc `{}` storage with `{}`",
                    record.allocator.display(),
                    allocator.display()
                ),
                source_path,
                Some(span),
            ));
        }
        Ok(record.elements.clone())
    }

    fn mark_value(&self, value: &RuntimeValue, reachable: &mut HashSet<RuntimeAllocationId>) {
        match value {
            RuntimeValue::Int(_)
            | RuntimeValue::F32(_)
            | RuntimeValue::F64(_)
            | RuntimeValue::Bool(_)
            | RuntimeValue::Allocator(_)
            | RuntimeValue::Null
            | RuntimeValue::ProcRef(_)
            | RuntimeValue::Closure { .. }
            | RuntimeValue::ProtocolObject { .. }
            | RuntimeValue::Gc
            | RuntimeValue::String(_)
            | RuntimeValue::Unit
            // Unions hold scalar plain data only; no traced edges.
            | RuntimeValue::Union { .. }
            | RuntimeValue::Pointer(
                RuntimePointer::Dangling
                | RuntimePointer::String { .. }
                | RuntimePointer::Frame { .. },
            ) => {}
            RuntimeValue::Struct(fields) => {
                for field in fields {
                    self.mark_value(field, reachable);
                }
            }
            RuntimeValue::Option(value) => {
                if let Some(value) = value {
                    self.mark_value(value, reachable);
                }
            }
            RuntimeValue::Slice(slice) => {
                if let Some(allocation) = slice.allocation {
                    self.mark_allocation(allocation, reachable);
                }
            }
            RuntimeValue::Pointer(RuntimePointer::Heap { allocation, .. }) => {
                self.mark_allocation(*allocation, reachable);
            }
        }
    }

    fn mark_allocation(
        &self,
        allocation: RuntimeAllocationId,
        reachable: &mut HashSet<RuntimeAllocationId>,
    ) {
        if !reachable.insert(allocation) {
            return;
        }
        let Some(allocation) = self.allocation(allocation) else {
            return;
        };
        if !matches!(allocation.allocator, AllocatorKind::Gc) {
            return;
        }
        for element in &allocation.elements {
            self.mark_value(element, reachable);
        }
    }

    fn live_allocation_count(&self) -> usize {
        self.allocations.iter().flatten().count()
    }
}
