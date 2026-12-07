use ysa_diagnostics::{SourceFile, Span};
use ysa_mir::{LocalId, Projection};

#[derive(Clone, Debug, PartialEq, Eq)]
/// Runtime representation of `RuntimeConfig`.
pub struct RuntimeConfig {
    /// Maximum nested interpreter calls. Values from 1 through 64 are supported.
    pub max_call_depth: usize,
    /// Maximum statements and terminators executed during one run.
    pub max_steps: u64,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_call_depth: 32,
            max_steps: 1_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Runtime alternatives for `RuntimeErrorKind`.
pub enum RuntimeErrorKind {
    /// An assertion report already contains its source location and trace.
    Assertion(String),
    /// The `Overflow` alternative.
    Overflow {
        /// Arithmetic operation that overflowed.
        op: &'static str,
    },
    /// The `DivideByZero` alternative.
    DivideByZero {
        /// Arithmetic operation whose divisor was zero.
        op: &'static str,
    },
    /// The `Message` alternative.
    Message(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Runtime representation of `RuntimeError`.
pub struct RuntimeError {
    /// The `kind` component.
    pub kind: RuntimeErrorKind,
    /// The `source_path` component.
    pub source_path: Option<String>,
    /// The `span` component.
    pub span: Option<Span>,
}

impl RuntimeError {
    pub(crate) fn at_source(mut self, path: Option<&str>, span: Span) -> Self {
        if self.span.is_none() {
            self.span = Some(span);
            self.source_path = path.map(str::to_owned);
        } else if self.source_path.is_none() {
            self.source_path = path.map(str::to_owned);
        }
        self
    }
    /// Performs the runtime `overflow` operation.
    #[must_use]
    pub fn overflow(op: &'static str, source_path: Option<String>, span: Option<Span>) -> Self {
        Self {
            kind: RuntimeErrorKind::Overflow { op },
            source_path,
            span,
        }
    }

    /// Performs the runtime `divide_by_zero` operation.
    #[must_use]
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

    /// Performs the runtime `message` operation.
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

    /// Performs the runtime `render` operation.
    #[must_use]
    pub fn render(&self, source: Option<&SourceFile>) -> String {
        let message = match &self.kind {
            RuntimeErrorKind::Assertion(report) => return report.clone(),
            RuntimeErrorKind::Overflow { op } => {
                format!("panic: checked arithmetic overflow in `{op}`")
            }
            RuntimeErrorKind::DivideByZero { op } => {
                format!("panic: divide by zero in `{op}`")
            }
            RuntimeErrorKind::Message(message) => format!("panic: {message}"),
        };

        match (source, self.span) {
            (Some(source), Some(span)) => format!("{}: {}", source.display_span(span), message),
            _ => message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Runtime alternatives for `RuntimeValue`.
pub enum RuntimeValue {
    /// The `Int` alternative.
    Int(i64),
    /// The `F32` alternative.
    F32(u32),
    /// The `F64` alternative.
    F64(u64),
    /// The `Bool` alternative.
    Bool(bool),
    /// The `String` alternative.
    String(String),
    /// The `Null` alternative.
    Null,
    /// The `ProcRef` alternative.
    ProcRef(ysa_mir::FunctionId),
    /// A procedure paired with its explicitly allocated raw environment.
    Closure {
        /// Environment-taking procedure identity.
        function: ysa_mir::FunctionId,
        /// Raw environment pointer.
        environment: RuntimePointer,
    },
    /// Object pointer paired with an immutable protocol method table.
    ProtocolObject {
        /// Concrete object pointer.
        object: RuntimePointer,
        /// Concrete method identities in protocol declaration order.
        methods: Vec<ysa_mir::FunctionId>,
    },
    /// The `Struct` alternative.
    Struct(Vec<RuntimeValue>),
    /// Untagged-union storage: the overlapping scalar members as one
    /// zero-padded integer bit pattern. Member access reinterprets the low
    /// bits of `bits` as the accessed member's type.
    Union {
        /// The overlapping storage bit pattern.
        bits: i64,
    },
    /// The `Option` alternative.
    Option(Option<Box<RuntimeValue>>),
    /// The `Slice` alternative.
    Slice(RuntimeSlice),
    /// The `Pointer` alternative.
    Pointer(RuntimePointer),
    /// The `Unit` alternative.
    Unit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Stable identity of one interpreter call frame.
pub struct RuntimeFrameId {
    /// Dense call-stack slot occupied by the frame.
    pub index: u32,
    /// Monotonic generation preventing stale pointers from aliasing a reused slot.
    pub generation: u64,
}

impl RuntimePointer {
    /// Returns the projections carried by frame pointers.
    pub(crate) fn projections(&self) -> &[Projection] {
        match self {
            RuntimePointer::Frame { projections, .. } => projections,
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Runtime representation of `RuntimeSlice`.
pub struct RuntimeSlice {
    /// Pointer to the first element, retaining the storage identity.
    pub pointer: RuntimePointer,
    /// The `len` component.
    pub len: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Runtime alternatives for `RuntimePointer`.
pub enum RuntimePointer {
    /// An element offset within the original pointer's storage region.
    Offset {
        /// Original storage pointer.
        base: Box<RuntimePointer>,
        /// Offset in elements, including a one-past-end position.
        offset: usize,
    },
    /// Opaque entry point for a type's reference visitor. It has no readable data bytes.
    TypeTrace(std::sync::Arc<ysa_sema::Type>),
    /// The `Dangling` alternative.
    Dangling,
    /// Immutable pointer into the owned bytes of an interpreted string value.
    String {
        /// Owned bytes keep the pointed-to storage alive independently of a frame.
        bytes: String,
        /// Current byte offset.
        byte_index: usize,
    },
    /// Pointer into a live interpreter call frame.
    Frame {
        /// Stable owning frame.
        frame: RuntimeFrameId,
        /// The `local` operand.
        local: LocalId,
        /// The `projections` operand.
        projections: Vec<Projection>,
    },
}
