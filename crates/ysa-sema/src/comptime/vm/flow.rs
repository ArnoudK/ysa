//! Non-local exits carried through compile-time expression evaluation.

use crate::comptime::{ComptimeValue, Span};

pub(in crate::comptime) enum VmExit {
    /// Evaluation failed; compiler diagnostics do not unwind YSA cleanup.
    Abort,
    /// A direct return or propagated error exits the current procedure.
    Return(Box<ComptimeValue>),
    /// A catch block gives a value to its enclosing catch expression.
    Give(Box<ComptimeValue>),
    /// Loop exits unwind lexical cleanup before the target loop handles them.
    Break {
        label: Option<String>,
        span: Span,
    },
    Continue {
        label: Option<String>,
        span: Span,
    },
}

pub(in crate::comptime) type VmResult<T> = Result<T, VmExit>;
