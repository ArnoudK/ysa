//! Target descriptions shared by the compiler, backend, and build driver.

mod build;
pub use build::{BackendKind, BuildProfile, LlvmCodeModel, LlvmRelocationModel};

/// Selects the execution environment produced by the compiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetKind {
    /// A native machine-code executable.
    Native,
    /// JavaScript output without a native architecture or operating system.
    JavaScript,
}

/// Machine architecture used by a compilation target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetArch {
    /// No native architecture, as used by JavaScript output.
    None,
    /// The 64-bit x86 architecture.
    X86_64,
    /// The 64-bit Arm architecture.
    Aarch64,
}

/// Operating system used by a compilation target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetOs {
    /// No native operating system, as used by JavaScript output.
    None,
    /// Linux.
    Linux,
    /// Windows.
    Windows,
}

/// A complete, validated compilation target description.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// Native Linux on 64-bit x86.
    LinuxX86_64,
    /// Native Linux on 64-bit Arm.
    LinuxAarch64,
    /// Native Windows on 64-bit x86 using the GNU toolchain.
    WindowsX86_64,
    /// JavaScript output without a native architecture or operating system.
    JavaScript,
}

impl Target {
    /// Native Linux on 64-bit x86.
    pub const LINUX_X86_64: Self = Self::LinuxX86_64;

    /// Native Linux on 64-bit Arm.
    pub const LINUX_AARCH64: Self = Self::LinuxAarch64;

    /// Native Windows on 64-bit x86 using the GNU toolchain.
    pub const WINDOWS_X86_64: Self = Self::WindowsX86_64;

    /// JavaScript without a native platform.
    pub const JAVASCRIPT: Self = Self::JavaScript;

    /// Returns the native target for the host running the compiler.
    #[must_use]
    pub fn host() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::LINUX_X86_64),
            ("linux", "aarch64") => Some(Self::LINUX_AARCH64),
            _ => None,
        }
    }

    /// Returns the stable name used by CLI flags and project configuration.
    #[must_use]
    pub fn config_name(self) -> &'static str {
        match self {
            Self::LINUX_X86_64 => "x86_64-linux",
            Self::LINUX_AARCH64 => "aarch64-linux",
            Self::WINDOWS_X86_64 => "x86_64-windows",
            Self::JAVASCRIPT => "javascript",
        }
    }

    /// Parses a native target name used by CLI flags and project configuration.
    #[must_use]
    pub fn parse_native(value: &str) -> Option<Self> {
        [
            Self::LINUX_X86_64,
            Self::LINUX_AARCH64,
            Self::WINDOWS_X86_64,
        ]
        .into_iter()
        .find(|target| target.config_name() == value)
    }

    /// Returns the execution environment represented by this target.
    ///
    #[must_use]
    pub fn kind(self) -> TargetKind {
        match self {
            Self::LINUX_X86_64 | Self::LINUX_AARCH64 | Self::WINDOWS_X86_64 => TargetKind::Native,
            Self::JAVASCRIPT => TargetKind::JavaScript,
        }
    }

    /// Returns the stable language-level name of this target kind.
    #[must_use]
    pub fn kind_name(self) -> &'static str {
        match self.kind() {
            TargetKind::Native => "native",
            TargetKind::JavaScript => "javascript",
        }
    }

    /// Returns the stable language-level name of the target architecture.
    #[must_use]
    pub fn arch_name(self) -> &'static str {
        match self.arch() {
            TargetArch::None => "none",
            TargetArch::X86_64 => "x86_64",
            TargetArch::Aarch64 => "aarch64",
        }
    }

    /// Returns the stable language-level name of the target operating system.
    #[must_use]
    pub fn os_name(self) -> &'static str {
        match self.os() {
            TargetOs::None => "none",
            TargetOs::Linux => "linux",
            TargetOs::Windows => "windows",
        }
    }

    /// Returns the canonical toolchain name of this target.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::LINUX_X86_64 => "x86_64-unknown-linux-gnu",
            Self::LINUX_AARCH64 => "aarch64-unknown-linux-gnu",
            Self::WINDOWS_X86_64 => "x86_64-pc-windows-gnu",
            Self::JAVASCRIPT => "javascript",
        }
    }

    /// Returns the target machine architecture.
    #[must_use]
    pub fn arch(self) -> TargetArch {
        match self {
            Self::LINUX_X86_64 | Self::WINDOWS_X86_64 => TargetArch::X86_64,
            Self::LINUX_AARCH64 => TargetArch::Aarch64,
            Self::JAVASCRIPT => TargetArch::None,
        }
    }

    /// Returns the target operating system.
    #[must_use]
    pub fn os(self) -> TargetOs {
        match self {
            Self::LINUX_X86_64 | Self::LINUX_AARCH64 => TargetOs::Linux,
            Self::WINDOWS_X86_64 => TargetOs::Windows,
            Self::JAVASCRIPT => TargetOs::None,
        }
    }

    /// Returns the LLVM target triple for native code generation.
    ///
    #[must_use]
    pub fn llvm_triple(self) -> Option<&'static str> {
        match self {
            Self::LINUX_X86_64 => Some("x86_64-unknown-linux-gnu"),
            Self::LINUX_AARCH64 => Some("aarch64-unknown-linux-gnu"),
            Self::WINDOWS_X86_64 => Some("x86_64-pc-windows-gnu"),
            Self::JAVASCRIPT => None,
        }
    }

    /// Returns the platform's native object-file extension without a leading dot.
    ///
    #[must_use]
    pub fn object_extension(self) -> Option<&'static str> {
        match self {
            Self::LINUX_X86_64 | Self::LINUX_AARCH64 | Self::WINDOWS_X86_64 => Some("o"),
            Self::JAVASCRIPT => None,
        }
    }

    /// Returns the native executable extension without a leading dot.
    ///
    #[must_use]
    pub fn executable_extension(self) -> Option<&'static str> {
        match self {
            Self::LINUX_X86_64 | Self::LINUX_AARCH64 => Some(""),
            Self::WINDOWS_X86_64 => Some("exe"),
            Self::JAVASCRIPT => None,
        }
    }

    /// Returns the native pointer size in bytes.
    ///
    #[must_use]
    pub fn pointer_size(self) -> Option<u64> {
        match self {
            Self::LINUX_X86_64 | Self::LINUX_AARCH64 | Self::WINDOWS_X86_64 => Some(8),
            Self::JAVASCRIPT => None,
        }
    }

    /// Returns the emulator executable used to run this target on the development host.
    ///
    #[must_use]
    pub fn runner_program(self) -> Option<&'static str> {
        match self {
            Self::LINUX_AARCH64 => Some("qemu-aarch64"),
            Self::WINDOWS_X86_64 => Some("wine"),
            Self::LINUX_X86_64 | Self::JAVASCRIPT => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Target, TargetArch, TargetKind, TargetOs};

    #[test]
    fn native_targets_expose_native_capabilities() {
        assert_eq!(Target::LINUX_X86_64.kind(), TargetKind::Native);
        assert_eq!(Target::LINUX_X86_64.arch(), TargetArch::X86_64);
        assert_eq!(Target::LINUX_X86_64.os(), TargetOs::Linux);
        assert_eq!(
            Target::LINUX_X86_64.llvm_triple(),
            Some("x86_64-unknown-linux-gnu")
        );
        assert_eq!(Target::LINUX_X86_64.object_extension(), Some("o"));
        assert_eq!(Target::LINUX_X86_64.executable_extension(), Some(""));
        assert_eq!(Target::LINUX_X86_64.pointer_size(), Some(8));
    }

    #[test]
    fn javascript_has_no_native_capabilities() {
        assert_eq!(Target::JAVASCRIPT.kind(), TargetKind::JavaScript);
        assert_eq!(Target::JAVASCRIPT.arch(), TargetArch::None);
        assert_eq!(Target::JAVASCRIPT.os(), TargetOs::None);
        assert_eq!(Target::JAVASCRIPT.llvm_triple(), None);
        assert_eq!(Target::JAVASCRIPT.object_extension(), None);
        assert_eq!(Target::JAVASCRIPT.executable_extension(), None);
        assert_eq!(Target::JAVASCRIPT.pointer_size(), None);
    }
}
