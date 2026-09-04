use crate::ModuleKey;
use ysa_diagnostics::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Ordering constraints for explicit atomic operations.
pub enum MemoryOrder {
    /// No inter-thread ordering beyond atomic modification order.
    Relaxed,
    /// Subsequent operations observe writes released by another thread.
    Acquire,
    /// Prior operations become visible to an acquiring thread.
    Release,
    /// Both acquire and release semantics.
    AcqRel,
    /// Participates in the single sequentially consistent order.
    SeqCst,
}

impl MemoryOrder {
    /// Stable source spelling for this ordering.
    #[must_use]
    pub fn display(self) -> &'static str {
        match self {
            Self::Relaxed => ".relaxed",
            Self::Acquire => ".acquire",
            Self::Release => ".release",
            Self::AcqRel => ".acq_rel",
            Self::SeqCst => ".seq_cst",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Semantic link directive kind alternatives.
pub enum LinkDirectiveKind {
    /// Represents the system library semantic form.
    SystemLibrary,
    /// Represents the js module semantic form.
    JsModule,
    /// Represents an exact native object file.
    ObjectFile,
    /// Represents an exact native static or shared library file.
    LibraryFile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Semantic link directive representation.
pub struct LinkDirective {
    /// The `span` component of this semantic value.
    pub span: Span,
    /// The `kind` component of this semantic value.
    pub kind: LinkDirectiveKind,
    /// The `name` component of this semantic value.
    pub name: String,
    /// Module whose directory relative paths are resolved against.
    pub module_key: ModuleKey,
}
