mod arithmetic;
mod eval;
mod place;
mod types;

#[cfg(test)]
mod tests;

pub use eval::run_main;
pub use types::{RuntimeConfig, RuntimeError, RuntimeErrorKind, RuntimePointer, RuntimeValue};
