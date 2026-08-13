//! Shared paths and native target labels for repository commands.

use std::{env, fs, path::PathBuf, time::SystemTime};

use ysa_target::Target;

pub(super) fn unique_temp_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_else(|error| panic!("system clock is before the Unix epoch: {error}"))
        .as_nanos();
    let dir = env::temp_dir().join(format!("{prefix}-{nanos}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap_or_else(|error| {
        panic!(
            "failed to create temporary directory {}: {error}",
            dir.display()
        )
    });
    dir
}

pub(super) fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| panic!("xtask manifest directory must have a workspace parent"))
        .to_path_buf()
}

pub(super) fn format_target(target: Target) -> &'static str {
    match target {
        Target::LINUX_X86_64 => "x86_64-linux",
        Target::LINUX_AARCH64 => "aarch64-linux",
        _ => panic!("target `{target:?}` does not have a native xtask label"),
    }
}
