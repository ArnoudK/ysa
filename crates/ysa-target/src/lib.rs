#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetKind {
    Native,
    JavaScript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetArch {
    None,
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetOs {
    None,
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub arch: TargetArch,
    pub os: TargetOs,
}

impl Target {
    pub const LINUX_X86_64: Self = Self {
        arch: TargetArch::X86_64,
        os: TargetOs::Linux,
    };

    pub const LINUX_AARCH64: Self = Self {
        arch: TargetArch::Aarch64,
        os: TargetOs::Linux,
    };

    pub fn kind(self) -> TargetKind {
        match self {
            Self::LINUX_X86_64 | Self::LINUX_AARCH64 => TargetKind::Native,
            Self {
                arch: TargetArch::None,
                os: TargetOs::None,
            } => TargetKind::JavaScript,
            _ => TargetKind::Native,
        }
    }

    pub fn kind_name(self) -> &'static str {
        match self.kind() {
            TargetKind::Native => "native",
            TargetKind::JavaScript => "javascript",
        }
    }

    pub fn arch_name(self) -> &'static str {
        match self.arch {
            TargetArch::None => "none",
            TargetArch::X86_64 => "x86_64",
            TargetArch::Aarch64 => "aarch64",
        }
    }

    pub fn os_name(self) -> &'static str {
        match self.os {
            TargetOs::None => "none",
            TargetOs::Linux => "linux",
        }
    }

    pub fn llvm_triple(self) -> &'static str {
        match self {
            Self::LINUX_X86_64 => "x86_64-unknown-linux-gnu",
            Self::LINUX_AARCH64 => "aarch64-unknown-linux-gnu",
            _ => panic!(
                "target `{}` does not have an LLVM native triple",
                self.kind_name()
            ),
        }
    }

    pub fn object_extension(self) -> &'static str {
        match self.os {
            TargetOs::Linux => "o",
            TargetOs::None => panic!(
                "target `{}` does not emit native object files",
                self.kind_name()
            ),
        }
    }

    pub fn executable_extension(self) -> &'static str {
        match self.os {
            TargetOs::Linux => "",
            TargetOs::None => panic!(
                "target `{}` does not emit native executables",
                self.kind_name()
            ),
        }
    }

    pub fn pointer_size(self) -> u64 {
        match self.arch {
            TargetArch::X86_64 | TargetArch::Aarch64 => 8,
            TargetArch::None => panic!(
                "target `{}` does not expose a native pointer size",
                self.kind_name()
            ),
        }
    }

    pub fn qemu_binary(self) -> Option<&'static str> {
        match self {
            Self::LINUX_X86_64 => None,
            Self::LINUX_AARCH64 => Some("qemu-aarch64"),
            _ => None,
        }
    }
}
