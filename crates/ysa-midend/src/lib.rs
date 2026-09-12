//! MIR optimization and shared runtime analysis.

pub mod effects;
mod optimize;

#[cfg(test)]
mod tests;

pub use optimize::{MirOptimizationError, optimize};
