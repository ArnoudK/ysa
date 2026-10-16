//! Bounded sequence views over frame and immutable string storage.

use ysa_mir::{MirModule, Projection};
use ysa_sema::Type;

use crate::{
    RuntimeError, RuntimePointer,
    place::{eval_pointer, pointer_root_type},
    state::RuntimeState,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum IndexAxis {
    String,
    Array,
    Scalar,
}

pub(crate) struct Region {
    base: RuntimePointer,
    axis: IndexAxis,
    start: usize,
    capacity: usize,
}

impl Region {
    pub(crate) fn remaining(&self) -> usize {
        self.capacity - self.start
    }

    pub(crate) fn overlaps(&self, other: &Self, count: usize) -> bool {
        count != 0
            && self.axis == other.axis
            && self.base == other.base
            && self.start < other.start + count
            && other.start < self.start + count
    }

    pub(crate) fn element(&self, index: usize) -> Result<RuntimePointer, RuntimeError> {
        if index >= self.remaining() {
            return Err(RuntimeError::message(
                "runtime sequence index out of bounds",
                None,
                None,
            ));
        }
        let position = self.start + index;
        let mut pointer = self.base.clone();
        match (&mut pointer, self.axis) {
            (RuntimePointer::String { byte_index, .. }, IndexAxis::String) => {
                *byte_index = position;
            }
            (RuntimePointer::Frame { projections, .. }, IndexAxis::Array) => {
                let index = u32::try_from(position)
                    .map_err(|error| RuntimeError::message(error.to_string(), None, None))?;
                projections.push(Projection::Field(index));
            }
            (_, IndexAxis::Scalar) => {}
            _ => {
                return Err(RuntimeError::message(
                    "runtime sequence region has an invalid index axis",
                    None,
                    None,
                ));
            }
        }
        Ok(pointer)
    }
}

pub(crate) fn offset_pointer(
    pointer: RuntimePointer,
    offset: usize,
) -> Result<RuntimePointer, RuntimeError> {
    if offset == 0 {
        return Ok(pointer);
    }
    let (base, offset) = match pointer {
        RuntimePointer::Offset {
            base,
            offset: previous,
        } => (
            base,
            previous.checked_add(offset).ok_or_else(|| {
                RuntimeError::message("runtime pointer offset overflow", None, None)
            })?,
        ),
        pointer => (Box::new(pointer), offset),
    };
    Ok(RuntimePointer::Offset { base, offset })
}

pub(crate) fn region(
    module: &MirModule,
    pointer: &RuntimePointer,
    state: &RuntimeState,
) -> Result<Region, RuntimeError> {
    if let RuntimePointer::Offset { base, offset } = pointer {
        let mut result = region(module, base, state)?;
        if *offset > result.remaining() {
            return Err(RuntimeError::message(
                "runtime pointer offset exceeds its storage",
                None,
                None,
            ));
        }
        result.start += offset;
        return Ok(result);
    }
    let mut base = pointer.clone();
    let (axis, start, capacity) = match &mut base {
        RuntimePointer::Dangling => (IndexAxis::Scalar, 0, 0),
        RuntimePointer::TypeTrace(_) => {
            return Err(RuntimeError::message(
                "type visitors have no readable storage",
                None,
                None,
            ));
        }
        RuntimePointer::String { bytes, byte_index } => {
            let start = *byte_index;
            *byte_index = 0;
            (IndexAxis::String, start, bytes.len())
        }
        RuntimePointer::Frame { .. } => {
            // Resolved array indexes are Field projections. The declared parent
            // type distinguishes an array element from an ordinary struct field.
            let projections = pointer.projections();
            let mut parent_ty = pointer_root_type(module, pointer, state);
            for projection in &projections[..projections.len().saturating_sub(1)] {
                parent_ty = match (parent_ty, projection) {
                    (Some(ty), Projection::Field(index)) => {
                        crate::place::projected_storage_type(module, &ty, *index).ok()
                    }
                    _ => None,
                };
            }
            if let (Some(Type::FixedArray { len, .. }), Some(Projection::Field(index))) =
                (parent_ty, projections.last())
            {
                let capacity = usize::try_from(len)
                    .map_err(|error| RuntimeError::message(error.to_string(), None, None))?;
                match &mut base {
                    RuntimePointer::Frame { projections, .. } => {
                        projections.pop();
                    }
                    _ => {
                        return Err(RuntimeError::message(
                            "runtime array region has no projections",
                            None,
                            None,
                        ));
                    }
                }
                // Validate the owning frame/allocation even for an empty view.
                eval_pointer(module, &base, state, None, None)?;
                (IndexAxis::Array, *index as usize, capacity)
            } else {
                eval_pointer(module, pointer, state, None, None)?;
                (IndexAxis::Scalar, 0, 1)
            }
        }
        RuntimePointer::Offset { .. } => {
            return Err(RuntimeError::message(
                "runtime offset was not normalized",
                None,
                None,
            ));
        }
    };
    if start > capacity {
        return Err(RuntimeError::message(
            "runtime pointer offset exceeds its storage",
            None,
            None,
        ));
    }
    Ok(Region {
        base,
        axis,
        start,
        capacity,
    })
}
