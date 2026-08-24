//! Deterministic MIR interpreter and runtime value model.

mod arithmetic;
mod eval;
mod heap;
mod place;
mod types;
mod union;

#[cfg(test)]
mod tests;

pub use eval::run_main;
pub use types::{RuntimeConfig, RuntimeError, RuntimeErrorKind, RuntimePointer, RuntimeValue};
