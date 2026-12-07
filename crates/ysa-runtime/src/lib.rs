//! Deterministic MIR interpreter and runtime value model.

mod arithmetic;
mod eval;
mod place;
mod sequence;
mod state;
mod types;
mod union;

#[cfg(test)]
mod tests;

pub use eval::{run_main, run_main_with_config};
pub use types::{RuntimeConfig, RuntimeError, RuntimeErrorKind, RuntimePointer, RuntimeValue};
