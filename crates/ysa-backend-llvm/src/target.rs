use inkwell::{
    OptimizationLevel,
    targets::{CodeModel, InitializationConfig, RelocMode, Target as LlvmTarget, TargetMachine},
};
use ysa_target::Target;

use crate::BackendError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Entry-shim emission switches for one compilation.
pub struct EntryOptions {
    /// Whether the `ysa_main_entry` host-entry wrapper should be emitted.
    ///
    /// Freestanding executables define their own `_start` and must not
    /// reference the wrapper or the runtime registration it performs.
    pub wrapper: bool,
    /// Whether a kernel-direct `_start` should be emitted.
    ///
    /// Kernel-direct executables link without libc start files; the emitted
    /// `_start` calls the entry wrapper and terminates through the
    /// `exit_group` syscall instead of returning to the C runtime.
    pub kernel_start: bool,
    /// Kernel runtime relationship for this object.
    pub kernel_runtime: KernelRuntime,
}

/// Kernel runtime relationship for one generated object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KernelRuntime {
    /// The object uses the hosted runtime.
    #[default]
    Disabled,
    /// The object references the kernel runtime owned by another object.
    Referenced,
    /// The object defines the kernel runtime for the executable.
    Defined,
}

impl KernelRuntime {
    /// Reports whether allocation must use kernel runtime symbols.
    #[must_use]
    pub const fn uses_kernel_allocators(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    /// Reports whether this object owns the runtime definitions.
    #[must_use]
    pub const fn defines_runtime(self) -> bool {
        matches!(self, Self::Defined)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Complete code-generation configuration.
pub struct CodegenOptions {
    /// Compilation target.
    pub target: Target,
    /// Whether textual LLVM IR should be retained.
    pub emit_ir: bool,
    /// Whether LLVM optimization should be enabled.
    pub optimize: bool,
    /// Which host-entry shims code generation should emit.
    pub entry: EntryOptions,
    /// LLVM-specific target configuration.
    pub llvm: LlvmTargetOptions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// LLVM target-machine configuration.
pub struct LlvmTargetOptions {
    /// Target CPU name.
    pub cpu: String,
    /// LLVM target feature strings.
    pub features: Vec<String>,
    /// Relocation model.
    pub reloc_model: LlvmRelocationModel,
    /// Code model.
    pub code_model: LlvmCodeModel,
}

impl Default for LlvmTargetOptions {
    fn default() -> Self {
        Self {
            cpu: "generic".to_string(),
            features: Vec::new(),
            reloc_model: LlvmRelocationModel::Default,
            code_model: LlvmCodeModel::Default,
        }
    }
}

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

impl LlvmRelocationModel {
    fn into_inkwell(self) -> RelocMode {
        match self {
            Self::Default => RelocMode::Default,
            Self::Static => RelocMode::Static,
            Self::Pic => RelocMode::PIC,
            Self::DynamicNoPic => RelocMode::DynamicNoPic,
        }
    }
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

impl LlvmCodeModel {
    fn into_inkwell(self) -> CodeModel {
        match self {
            Self::Default => CodeModel::Default,
            Self::Small => CodeModel::Small,
            Self::Kernel => CodeModel::Kernel,
            Self::Medium => CodeModel::Medium,
            Self::Large => CodeModel::Large,
        }
    }
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            target: Target::LINUX_X86_64,
            emit_ir: false,
            optimize: false,
            entry: EntryOptions {
                wrapper: true,
                kernel_start: false,
                kernel_runtime: KernelRuntime::Disabled,
            },
            llvm: LlvmTargetOptions::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Host execution command for a compiled binary.
pub struct ExecutionPlan {
    /// Executable or emulator program.
    pub program: String,
    /// Arguments passed to the program.
    pub args: Vec<String>,
}

/// Exported native entry-wrapper symbol.
pub const ENTRY_WRAPPER_NAME: &str = "ysa_main_entry";

impl ExecutionPlan {
    /// Builds the explicit host or QEMU execution plan for a target binary.
    #[must_use]
    pub fn for_binary(target: Target, path: impl Into<String>) -> Self {
        let path = path.into();
        match target.qemu_binary() {
            Some(qemu) => Self {
                program: qemu.to_string(),
                args: vec![path],
            },
            None => Self {
                program: path,
                args: Vec::new(),
            },
        }
    }
}

pub(crate) fn initialize_llvm() {
    LlvmTarget::initialize_x86(&InitializationConfig::default());
    LlvmTarget::initialize_aarch64(&InitializationConfig::default());
}

pub(crate) fn create_target_machine(
    target: Target,
    optimize: bool,
    llvm_options: &LlvmTargetOptions,
) -> Result<TargetMachine, BackendError> {
    let triple_name = target.llvm_triple().ok_or_else(|| {
        BackendError::Unsupported(format!(
            "target `{}` does not support native LLVM code generation",
            target.name()
        ))
    })?;
    let triple = inkwell::targets::TargetTriple::create(triple_name);
    let llvm_target =
        LlvmTarget::from_triple(&triple).map_err(|error| BackendError::Llvm(error.to_string()))?;
    let optimization = if optimize {
        OptimizationLevel::Default
    } else {
        OptimizationLevel::None
    };
    llvm_target
        .create_target_machine(
            &triple,
            &llvm_options.cpu,
            &llvm_options.features.join(","),
            optimization,
            llvm_options.reloc_model.into_inkwell(),
            llvm_options.code_model.into_inkwell(),
        )
        .ok_or_else(|| {
            BackendError::Llvm(format!(
                "failed to create LLVM target machine for `{triple_name}`"
            ))
        })
}
