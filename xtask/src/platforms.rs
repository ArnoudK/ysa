//! Host and supplemental cross-platform test orchestration.

use std::process::{Command, Stdio};

use crate::support::run_in_repo;

pub(super) fn run(args: Vec<String>) -> Result<(), String> {
    if let Some(argument) = args.into_iter().next() {
        return Err(format!("unknown test-all-platforms option `{argument}`"));
    }
    require_command("cargo")?;
    require_command("clang")?;
    require_command("aarch64-linux-gnu-gcc")?;
    require_command("qemu-aarch64")?;
    require_command("x86_64-w64-mingw32-gcc")?;
    require_command("wine")?;

    println!("==> host workspace tests");
    run_in_repo(
        Command::new("cargo")
            .arg("test")
            .arg("-q")
            .arg("--workspace")
            .stdin(Stdio::inherit()),
    )?;

    println!("==> aarch64-linux native e2e tests via qemu-aarch64");
    run_in_repo(
        Command::new("cargo")
            .arg("test")
            .arg("-q")
            .arg("-p")
            .arg("ysa-driver")
            .env("YSA_NATIVE_E2E_TARGET", "aarch64-linux")
            .stdin(Stdio::inherit()),
    )?;

    println!("==> shared Linux and Windows runtime matrix (debug and release)");
    crate::native_matrix::run(Vec::new())?;

    println!("all platform tests passed");
    Ok(())
}

fn require_command(name: &str) -> Result<(), String> {
    Command::new(name)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("missing required command `{name}`: {error}"))
        .and_then(|status| {
            status
                .success()
                .then_some(())
                .ok_or_else(|| format!("required command `{name}` failed --version"))
        })
}
