//! Repeated native threaded garbage-collector stress command.

use std::{process::Command, time::Duration};

use ysa_driver::{
    BuildProfile, NativeBuildOptions, NativeToolchainOptions, build_native_executable, host_target,
    parse_target_name,
};

use crate::support::{TempDir, command_output_with_timeout, repo_root};

pub(super) fn run(args: Vec<String>) -> Result<(), String> {
    let mut iterations = 1_000_u64;
    let mut target = None;
    let mut toolchain = NativeToolchainOptions::default();
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--iterations" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--iterations`".to_string())?;
                iterations = value.parse().map_err(|error| {
                    format!("invalid GC stress iteration count `{value}`: {error}")
                })?;
            }
            "--target" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--target`".to_string())?;
                target = Some(
                    parse_target_name(&value).ok_or_else(|| format!("unknown target `{value}`"))?,
                );
            }
            "--runner" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--runner`".to_string())?;
                let mut runner = vec![value];
                for next in iter.by_ref() {
                    if next == "--" {
                        break;
                    }
                    runner.push(next);
                }
                toolchain.runner = Some(runner);
            }
            other => return Err(format!("unknown gc-stress option `{other}`")),
        }
    }
    if iterations == 0 {
        return Err("GC stress iteration count must be greater than zero".to_string());
    }
    let target = match target {
        Some(target) => target,
        None => {
            host_target().map_err(|error| format!("failed to detect host target: {error:?}"))?
        }
    };
    let source_path = repo_root()?.join("e2e/cases/gc/concurrent_stress.ysa");
    let build_dir = TempDir::new("ysa-gc-stress")?;
    let output_path = build_dir.path().join("concurrent-stress");
    let artifact = build_native_executable(
        source_path
            .to_str()
            .ok_or_else(|| format!("non-utf8 path {}", source_path.display()))?,
        &NativeBuildOptions {
            target,
            output_path: Some(output_path),
            profile: BuildProfile::Release,
            toolchain,
            ..NativeBuildOptions::default()
        },
    )
    .map_err(|error| format!("failed to build the threaded GC stress workload: {error:?}"))?;

    for iteration in 0..iterations {
        let mut command = Command::new(&artifact.execution_plan.program);
        command.args(&artifact.execution_plan.args);
        let output =
            command_output_with_timeout(&mut command, Duration::from_mins(1)).map_err(|error| {
                format!(
                    "GC stress iteration {iteration} failed to execute {}: {error}",
                    artifact.execution_plan.program
                )
            })?;
        if output.status.code() != Some(9) || !output.stdout.is_empty() || !output.stderr.is_empty()
        {
            return Err(format!(
                "GC stress iteration {iteration} disagreed: status={:?}, stdout={:?}, stderr={:?}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    println!(
        "threaded GC stress: {iterations} iteration(s) passed for {}",
        target.config_name()
    );
    Ok(())
}
