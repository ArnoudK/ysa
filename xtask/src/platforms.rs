//! Host and supplemental cross-platform test orchestration.

use std::process::{Command, Stdio};

use crate::support::repo_root;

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
    require_command("python3")?;

    println!("==> host workspace tests");
    run_command(
        Command::new("cargo")
            .arg("test")
            .arg("-q")
            .args(["--workspace", "-j", "10", "--", "--test-threads=10"])
            .stdin(Stdio::inherit()),
    )?;

    println!("==> aarch64-linux native e2e tests via qemu-aarch64");
    run_command(
        Command::new("cargo")
            .arg("test")
            .arg("-q")
            .arg("-p")
            .arg("ysa-driver")
            .args(["-j", "10", "--", "--test-threads=10"])
            .env("YSA_NATIVE_E2E_TARGET", "aarch64-linux")
            .stdin(Stdio::inherit()),
    )?;

    println!("==> shared Linux and Windows runtime matrix (debug and release)");
    run_command(Command::new("cargo").args(["build", "--locked", "-p", "ysa-cli", "-j", "10"]))?;
    run_command(Command::new("python3").arg("scripts/native-matrix.py"))?;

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

fn run_command(command: &mut Command) -> Result<(), String> {
    command.current_dir(repo_root());
    let rendered = format_command(command);
    let status = command
        .status()
        .map_err(|error| format!("failed to run `{rendered}`: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("command failed: `{rendered}`"))
}

fn format_command(command: &Command) -> String {
    let mut parts = vec![command.get_program().to_string_lossy().into_owned()];
    parts.extend(
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned()),
    );
    parts.join(" ")
}
