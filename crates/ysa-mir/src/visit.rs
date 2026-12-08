//! Shared, exhaustive traversal of executable MIR places, their local IDs,
//! and the control-flow edges between blocks.

use crate::{
    BasicBlockId, LocalId, MirAsmDirection, Operand, Place, PlaceIndex, Projection, Rvalue,
    Statement, Terminator,
};

// Generate both borrow modes from the same operand inventory. Adding an rvalue
// requires updating this exhaustive match once, for analysis and rewriting alike.
macro_rules! place_visitors {
    ($method:ident, $($mut:tt)?) => {
        impl Operand {
            /// Visits each referenced place in evaluation order.
            ///
            /// # Errors
            /// Stops at the first error returned by the visitor.
            pub fn $method<E>(
                & $($mut)? self,
                visit: &mut impl FnMut(& $($mut)? Place) -> Result<(), E>,
            ) -> Result<(), E> {
                match self {
                    Self::Copy(place) => visit(place),
                    Self::Const(_) => Ok(()),
                }
            }
        }

        impl Rvalue {
            /// Visits each referenced place, including assertion snapshots.
            ///
            /// # Errors
            /// Stops at the first error returned by the visitor.
            pub fn $method<E>(
                & $($mut)? self,
                visit: &mut impl FnMut(& $($mut)? Place) -> Result<(), E>,
            ) -> Result<(), E> {
                match self {
                    Self::TypeTrace { .. } | Self::GcEnable { .. } | Self::InitGc { .. } => {}
                    Self::Assert { condition, info, .. } => {
                        condition.$method(visit)?;
                        for capture in & $($mut)? info.captures {
                            capture.snapshot.$method(visit)?;
                        }
                    }
                    Self::Use { operand, .. } | Self::Not { operand, .. }
                    | Self::ArraySplat { value: operand, .. }
                    | Self::AtomicInit { value: operand, .. }
                    | Self::AtomicLoad { pointer: operand, .. }
                    | Self::VolatileLoad { pointer: operand, .. }
                    | Self::Cast { value: operand, .. }
                    | Self::Closure { environment: operand, .. }
                    | Self::ProtocolObject { object: operand, .. } => operand.$method(visit)?,
                    Self::Binary { lhs, rhs, .. } | Self::Compare { lhs, rhs, .. } => {
                        lhs.$method(visit)?;
                        rhs.$method(visit)?;
                    }
                    Self::AtomicStore { pointer, value, .. }
                    | Self::AtomicRmw { pointer, value, .. }
                    | Self::VolatileStore { pointer, value, .. } => {
                        pointer.$method(visit)?;
                        value.$method(visit)?;
                    }
                    Self::AtomicCompareExchange { pointer, expected, desired, .. } => {
                        pointer.$method(visit)?;
                        expected.$method(visit)?;
                        desired.$method(visit)?;
                    }
                    Self::GcSpawn { gc, arg, out, .. } => {
                        gc.$method(visit)?;
                        arg.$method(visit)?;
                        out.$method(visit)?;
                    }
                    Self::GcJoin { gc, handle, .. } => {
                        gc.$method(visit)?;
                        handle.$method(visit)?;
                    }
                    Self::AggregateStruct { fields, .. } => {
                        for field in fields { field.$method(visit)?; }
                    }
                    Self::Variant { payload, .. } => {
                        if let Some(payload) = payload { payload.$method(visit)?; }
                    }
                    Self::AddressOf { place, .. } => visit(place)?,
                    Self::MemCopy { dst, src, count, .. } => {
                        dst.$method(visit)?;
                        src.$method(visit)?;
                        if let Some(count) = count { count.$method(visit)?; }
                    }
                    Self::MemSet { dst, value, .. } => {
                        dst.$method(visit)?;
                        value.$method(visit)?;
                    }
                    Self::SliceIndex { slice, index, .. } => {
                        slice.$method(visit)?;
                        index.$method(visit)?;
                    }
                    Self::SliceFromPtr { ptr, len, .. } => {
                        ptr.$method(visit)?;
                        len.$method(visit)?;
                    }
                    Self::SliceRange { slice, start, end, .. } => {
                        slice.$method(visit)?;
                        start.$method(visit)?;
                        if let Some(end) = end { end.$method(visit)?; }
                    }
                    Self::Call { args, .. } => {
                        for arg in & $($mut)? **args { arg.$method(visit)?; }
                    }
                    Self::CallPtr { callee, args, .. } => {
                        callee.$method(visit)?;
                        for arg in & $($mut)? **args { arg.$method(visit)?; }
                    }
                    Self::ProtocolCall { object, args, .. } => {
                        object.$method(visit)?;
                        for arg in & $($mut)? **args { arg.$method(visit)?; }
                    }
                }
                Ok(())
            }
        }

        impl Statement {
            /// Visits assignment destinations and executable operand places.
            /// Ignores the unused input placeholder of an assembly `out` operand.
            ///
            /// # Errors
            /// Stops at the first error returned by the visitor.
            pub fn $method<E>(
                & $($mut)? self,
                visit: &mut impl FnMut(& $($mut)? Place) -> Result<(), E>,
            ) -> Result<(), E> {
                match self {
                    Self::Assign { target, value, .. } => {
                        visit(target)?;
                        value.$method(visit)?;
                    }
                    Self::Eval { value, .. } => value.$method(visit)?,
                    Self::Asm { operands, .. } => {
                        for operand in operands {
                            if operand.direction != MirAsmDirection::In
                                && let Some(place) = & $($mut)? operand.place { visit(place)?; }
                            if operand.direction != MirAsmDirection::Out {
                                operand.value.$method(visit)?;
                            }
                        }
                    }
                }
                Ok(())
            }
        }

        impl Terminator {
            /// Visits returned operands and branch discriminants.
            ///
            /// # Errors
            /// Stops at the first error returned by the visitor.
            pub fn $method<E>(
                & $($mut)? self,
                visit: &mut impl FnMut(& $($mut)? Place) -> Result<(), E>,
            ) -> Result<(), E> {
                match self {
                    Self::Return { value: Some(value), .. } => value.$method(visit),
                    Self::Switch { discr, .. } => discr.$method(visit),
                    Self::Unreachable { .. }
                    | Self::NoArmMatched { .. }
                    | Self::Return { value: None, .. }
                    | Self::Goto { .. } => Ok(()),
                }
            }
        }
    };
}

place_visitors!(try_visit_places,);
place_visitors!(try_visit_places_mut, mut);

impl Terminator {
    /// Visits every block this terminator can transfer control to, in arm
    /// order with a switch's `otherwise` last.
    pub fn for_each_successor(&self, mut visit: impl FnMut(BasicBlockId)) {
        match self {
            Self::Goto { target, .. } => visit(*target),
            Self::Switch {
                arms, otherwise, ..
            } => {
                for (_, target) in arms {
                    visit(*target);
                }
                if let Some(target) = otherwise {
                    visit(*target);
                }
            }
            Self::Return { .. } | Self::Unreachable { .. } | Self::NoArmMatched { .. } => {}
        }
    }
}

impl Place {
    /// Visits the base local and every local used in an index projection.
    pub fn visit_locals(&self, mut visit: impl FnMut(LocalId)) {
        visit(self.local);
        for projection in &self.projections {
            if let Projection::Index(PlaceIndex::Local(local)) = projection {
                visit(*local);
            }
        }
    }

    /// Rewrites the base local and index locals without rebuilding projections.
    ///
    /// # Errors
    /// Stops at the first error returned by the visitor.
    pub fn try_visit_locals_mut<E>(
        &mut self,
        visit: &mut impl FnMut(&mut LocalId) -> Result<(), E>,
    ) -> Result<(), E> {
        visit(&mut self.local)?;
        for projection in &mut self.projections {
            if let Projection::Index(PlaceIndex::Local(local)) = projection {
                visit(local)?;
            }
        }
        Ok(())
    }
}

macro_rules! local_visitors {
    ($($ty:ty),+ $(,)?) => {$(
        impl $ty {
            /// Visits every executable local reference, including destinations.
            pub fn visit_locals(&self, mut visit: impl FnMut(LocalId)) {
                let result = self.try_visit_places(&mut |place| {
                    place.visit_locals(&mut visit);
                    Ok::<(), std::convert::Infallible>(())
                });
                match result { Ok(()) => {}, Err(never) => match never {} }
            }
        }
    )+};
}

local_visitors!(Operand, Rvalue, Statement, Terminator);

impl Statement {
    /// Visits locals read by this statement. A projected destination reads its
    /// base and indices; a bare destination only defines its local.
    pub fn visit_local_uses(&self, mut visit: impl FnMut(LocalId)) {
        match self {
            Self::Assign { target, value, .. } => {
                if !target.projections.is_empty() {
                    target.visit_locals(&mut visit);
                }
                value.visit_locals(visit);
            }
            Self::Eval { value, .. } => value.visit_locals(visit),
            Self::Asm { operands, .. } => {
                for operand in operands {
                    if operand.direction != MirAsmDirection::In
                        && let Some(place) = &operand.place
                        && !place.projections.is_empty()
                    {
                        place.visit_locals(&mut visit);
                    }
                    if operand.direction != MirAsmDirection::Out {
                        operand.value.visit_locals(&mut visit);
                    }
                }
            }
        }
    }
}
