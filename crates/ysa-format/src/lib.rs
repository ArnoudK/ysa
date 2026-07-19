//! Canonical source formatter for YSA syntax.

mod format;

#[cfg(test)]
mod tests;

pub use format::{FormatError, format_module, format_source};
