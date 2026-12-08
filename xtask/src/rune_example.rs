//! Builds the Rune task-list example and checks or rewrites its snapshots.
//!
//! The bridge's first build downloads Rune, needs the Rust toolchain the
//! bridge pins, and rendering needs a GPU adapter (a software adapter such as
//! llvmpipe works). That is why `ci` does not run it.

use std::process::Command;

use crate::support::{format_command, repo_root, run_in_repo};

const BRIDGE_DIR: &str = "examples/rune/bridge";
const APP: &str = "examples/rune/main.ysa";
const EXECUTABLE: &str = "out/rune-example/tasks";
const SNAPSHOTS: &str = "examples/rune/snapshots";

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let mode = match args {
        [] => "check",
        [mode] if mode == "check" || mode == "render" => mode.as_str(),
        _ => return Err("usage: cargo run -p xtask -- rune-example [check|render]".to_string()),
    };
    build_bridge()?;
    run_in_repo(Command::new("cargo").args([
        "run", "--locked", "--quiet", "-p", "ysa-cli", "--", "build", APP, "-o", EXECUTABLE,
    ]))?;
    run_in_repo(Command::new(repo_root()?.join(EXECUTABLE)).args([mode, SNAPSHOTS]))
}

/// Builds the bridge from its own directory, where rustup selects the
/// toolchain in its `rust-toolchain.toml` instead of the workspace's.
fn build_bridge() -> Result<(), String> {
    let mut command = Command::new("cargo");
    command
        .current_dir(repo_root()?.join(BRIDGE_DIR))
        .env_remove("RUSTUP_TOOLCHAIN")
        .args(["build", "--release", "--locked"]);
    let rendered = format_command(&command);
    let status = command
        .status()
        .map_err(|error| format!("failed to run `{rendered}`: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("command failed ({status}): `{rendered}` in {BRIDGE_DIR}"))
}
