//! Build and code generation selections shared without linking LLVM.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// LLVM relocation model selection.
pub enum LlvmRelocationModel {
    /// LLVM's default relocation model.
    Default,
    /// Static relocation.
    Static,
    /// Position-independent code.
    Pic,
    /// Dynamic linking without position-independent code.
    DynamicNoPic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// LLVM code model selection.
pub enum LlvmCodeModel {
    /// LLVM's default code model.
    Default,
    /// Small code model.
    Small,
    /// Kernel code model.
    Kernel,
    /// Medium code model.
    Medium,
    /// Large code model.
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Compiler backend selection.
pub enum BackendKind {
    /// The `Llvm` alternative.
    Llvm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Compilation profile selection.
pub enum BuildProfile {
    /// The `Dev` alternative.
    Dev,
    /// The `Release` alternative.
    Release,
}

impl BackendKind {
    /// Parses the stable build-script and command-line spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "llvm" => Some(Self::Llvm),
            _ => None,
        }
    }
}
impl BuildProfile {
    /// Parses the stable build-script and command-line spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dev" => Some(Self::Dev),
            "release" => Some(Self::Release),
            _ => None,
        }
    }
}
impl LlvmRelocationModel {
    /// Parses the stable build-script and command-line spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "static" => Some(Self::Static),
            "pic" => Some(Self::Pic),
            "dynamic-no-pic" => Some(Self::DynamicNoPic),
            _ => None,
        }
    }
}
impl LlvmCodeModel {
    /// Parses the stable build-script and command-line spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Self::Default),
            "small" => Some(Self::Small),
            "kernel" => Some(Self::Kernel),
            "medium" => Some(Self::Medium),
            "large" => Some(Self::Large),
            _ => None,
        }
    }
}
