use std::fmt;

use ysa_diagnostics::Span;

#[derive(Clone, Debug, PartialEq, Eq)]
/// Failure produced while converting a semantic module into MIR.
pub struct MirLowerError {
    /// Source file containing the construct that could not be lowered.
    pub source_path: Option<String>,
    /// Source range responsible for the failure, when available.
    pub span: Option<Span>,
    /// Procedure being lowered, when available.
    pub function: Option<String>,
    /// Human-readable explanation of the failed invariant or unsupported construct.
    pub message: String,
}

impl fmt::Display for MirLowerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(function) = &self.function {
            write!(
                formatter,
                "failed to lower MIR for function `{function}`: {}",
                self.message
            )
        } else {
            write!(formatter, "failed to lower MIR: {}", self.message)
        }
    }
}

impl std::error::Error for MirLowerError {}

pub(super) fn lower_error(
    source_path: Option<&str>,
    span: Option<Span>,
    function: Option<&str>,
    message: impl Into<String>,
) -> MirLowerError {
    MirLowerError {
        source_path: source_path.map(str::to_string),
        span,
        function: function.map(str::to_string),
        message: message.into(),
    }
}

pub(super) fn try_index_u32(
    index: usize,
    arena: &str,
    source_path: Option<&str>,
    span: Option<Span>,
    function: Option<&str>,
) -> Result<u32, MirLowerError> {
    u32::try_from(index).map_err(|_| {
        lower_error(
            source_path,
            span,
            function,
            format!("{arena} exceeded the supported u32 identifier space"),
        )
    })
}
