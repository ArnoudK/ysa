//! MIR optimization passes.

mod optimize;

#[cfg(test)]
mod tests;

pub use optimize::{MirOptimizationError, optimize};
