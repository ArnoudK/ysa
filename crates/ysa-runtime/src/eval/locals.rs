use ysa_diagnostics::Span;
use ysa_mir::LocalId;

use crate::{
    state::RuntimeLocals,
    types::{RuntimeError, RuntimeValue},
};

pub(crate) fn local_value<'a>(
    locals: &'a RuntimeLocals,
    local: LocalId,
    message: &'static str,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<&'a RuntimeValue, RuntimeError> {
    locals
        .get(local.0 as usize)
        .and_then(Option::as_ref)
        .ok_or_else(|| RuntimeError::message(message, source_path, span))
}

pub(crate) fn local_value_mut<'a>(
    locals: &'a mut RuntimeLocals,
    local: LocalId,
    message: &'static str,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<&'a mut RuntimeValue, RuntimeError> {
    locals
        .get_mut(local.0 as usize)
        .and_then(Option::as_mut)
        .ok_or_else(|| RuntimeError::message(message, source_path, span))
}

pub(crate) fn set_local_value(
    locals: &mut RuntimeLocals,
    local: LocalId,
    value: RuntimeValue,
    source_path: Option<String>,
    span: Option<Span>,
) -> Result<(), RuntimeError> {
    let slot = locals.get_mut(local.0 as usize).ok_or_else(|| {
        RuntimeError::message("runtime local id out of bounds", source_path, span)
    })?;
    *slot = Some(value);
    Ok(())
}
