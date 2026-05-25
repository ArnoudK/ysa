use ysa_diagnostics::{SourceFile, Span};
use ysa_mir::{LocalId, Projection};
use ysa_sema::AllocatorKind;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub target: String,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            target: "x86_64".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeErrorKind {
    Overflow { op: &'static str },
    DivideByZero { op: &'static str },
    Message(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeError {
    pub kind: RuntimeErrorKind,
    pub source_path: Option<String>,
    pub span: Option<Span>,
}

impl RuntimeError {
    pub fn overflow(op: &'static str, source_path: Option<String>, span: Option<Span>) -> Self {
        Self {
            kind: RuntimeErrorKind::Overflow { op },
            source_path,
            span,
        }
    }

    pub fn divide_by_zero(
        op: &'static str,
        source_path: Option<String>,
        span: Option<Span>,
    ) -> Self {
        Self {
            kind: RuntimeErrorKind::DivideByZero { op },
            source_path,
            span,
        }
    }

    pub fn message(
        message: impl Into<String>,
        source_path: Option<String>,
        span: Option<Span>,
    ) -> Self {
        Self {
            kind: RuntimeErrorKind::Message(message.into()),
            source_path,
            span,
        }
    }

    pub fn render(&self, source: Option<&SourceFile>) -> String {
        let message = match &self.kind {
            RuntimeErrorKind::Overflow { op } => {
                format!("panic: checked arithmetic overflow in `{}`", op)
            }
            RuntimeErrorKind::DivideByZero { op } => {
                format!("panic: divide by zero in `{}`", op)
            }
            RuntimeErrorKind::Message(message) => format!("panic: {}", message),
        };

        match (source, self.span) {
            (Some(source), Some(span)) => format!("{}: {}", source.display_span(span), message),
            _ => message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeValue {
    Int(i64),
    F32(u32),
    F64(u64),
    Bool(bool),
    String(String),
    Allocator(AllocatorKind),
    Null,
    ProcRef(String),
    Gc,
    Struct(Vec<RuntimeValue>),
    Option(Option<Box<RuntimeValue>>),
    Slice(RuntimeSlice),
    Pointer(RuntimePointer),
    Unit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RuntimeAllocationId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSlice {
    pub allocation: Option<RuntimeAllocationId>,
    pub offset: usize,
    pub len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimePointer {
    Dangling,
    Local {
        local: LocalId,
        projections: Vec<Projection>,
    },
    Heap {
        allocation: RuntimeAllocationId,
        element_index: usize,
        projections: Vec<Projection>,
    },
}
