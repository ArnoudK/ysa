use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
    time::{Instant, SystemTime},
};

use serde::Deserialize;
use ysa_db::LspWorkspace;

use crate::support::{TempDir, repo_root};

/// A source file of a leaf crate (nothing in the workspace depends on `ysa-cli`); touching it
/// makes the incremental check re-check one crate without cascading through the workspace.
const INCREMENTAL_TOUCH_PATH: &str = "apps/ysa-cli/src/main.rs";

/// Incremental check samples; the median is reported so one noisy run cannot pass or fail
/// the budget on its own.
const INCREMENTAL_SAMPLES: usize = 5;

#[derive(Clone, Copy, Debug, Deserialize)]
struct Budgets {
    compile_wall_ms: u64,
    compile_allocations: u64,
    compile_allocated_bytes: u64,
    compile_peak_rss_kib: u64,
    lsp_open_us: u64,
    lsp_change_us: u64,
    clean_check_ms: u64,
    incremental_check_ms: u64,
}

#[derive(Clone, Copy, Debug)]
struct Measurements {
    compile_wall_ms: u128,
    compile_allocations: u64,
    compile_allocated_bytes: u64,
    compile_peak_rss_kib: u64,
    lsp_open_us: u128,
    lsp_change_us: u128,
    clean_check_ms: Option<u128>,
    incremental_check_ms: Option<u128>,
}

pub(crate) fn run(args: Vec<String>) -> Result<(), String> {
    let mut quick = false;
    let mut check = true;
    for argument in args {
        match argument.as_str() {
            "--quick" => quick = true,
            "--no-check" => check = false,
            other => return Err(format!("unknown benchmark option `{other}`")),
        }
    }

    let root = repo_root()?;
    let budgets = read_budgets(&root)?;
    let source_path = root.join("examples/file_indexer/main.ysa");
    let source = fs::read_to_string(&source_path)
        .map_err(|error| format!("failed to read `{}`: {error}", source_path.display()))?;

    let compile_started = Instant::now();
    let target = ysa_driver::host_target()
        .map_err(|error| format!("failed to select benchmark host target: {error}"))?;
    let output = ysa_driver::compile_path_for_target(source_path.to_string_lossy(), target)
        .map_err(|error| format!("benchmark compilation failed: {error}"))?;
    if !output.diagnostics.is_empty() {
        return Err(format!(
            "benchmark source produced diagnostics: {:?}",
            output.diagnostics
        ));
    }
    let compile_wall_ms = compile_started.elapsed().as_millis();
    let compile_peak_rss_kib = measure_compile_peak_rss(&source_path)?;

    let mut workspace = LspWorkspace::new()
        .map_err(|error| format!("failed to initialize benchmark LSP workspace: {error}"))?;
    let path = source_path.to_string_lossy().into_owned();
    let lsp_open_started = Instant::now();
    workspace.open_document(path.clone(), source.clone());
    let _ = workspace.diagnostics(&path);
    let lsp_open_us = lsp_open_started.elapsed().as_micros();
    let lsp_change_started = Instant::now();
    workspace.change_document(&path, format!("{source}\n"));
    let _ = workspace.completions_at(&path, source.len());
    let lsp_change_us = lsp_change_started.elapsed().as_micros();

    let (clean_check_ms, incremental_check_ms) = if quick {
        (None, None)
    } else {
        // The guard removes the multi-gigabyte target directory on every exit path.
        let target_dir = TempDir::new("ysa-benchmark-target")?;
        let clean = measure_cargo_check(&root, target_dir.path())?;
        let mut samples = Vec::with_capacity(INCREMENTAL_SAMPLES);
        for _ in 0..INCREMENTAL_SAMPLES {
            touch(&root.join(INCREMENTAL_TOUCH_PATH))?;
            samples.push(measure_cargo_check(&root, target_dir.path())?);
        }
        (Some(clean), Some(median(&mut samples)?))
    };

    let measurements = Measurements {
        compile_wall_ms,
        compile_allocations: output.metrics.allocations.allocation_count,
        compile_allocated_bytes: output.metrics.allocations.allocated_bytes,
        compile_peak_rss_kib,
        lsp_open_us,
        lsp_change_us,
        clean_check_ms,
        incremental_check_ms,
    };
    print_measurements(measurements);
    if check {
        enforce_budgets(measurements, budgets)?;
    }
    Ok(())
}

pub(crate) fn run_compile_child(args: Vec<String>) -> Result<(), String> {
    let mut args = args.into_iter();
    let Some(path) = args.next() else {
        return Err("benchmark compile child requires exactly one source path".to_string());
    };
    if args.next().is_some() {
        return Err("benchmark compile child requires exactly one source path".to_string());
    }
    let target = ysa_driver::host_target()
        .map_err(|error| format!("failed to select benchmark host target: {error}"))?;
    let output = ysa_driver::compile_path_for_target(path, target)
        .map_err(|error| format!("benchmark child compilation failed: {error}"))?;
    if output.diagnostics.is_empty() {
        println!("{}", process_peak_rss_kib()?);
        Ok(())
    } else {
        Err(format!(
            "benchmark child source produced diagnostics: {:?}",
            output.diagnostics
        ))
    }
}

fn measure_compile_peak_rss(source_path: &Path) -> Result<u64, String> {
    let current_executable = env::current_exe()
        .map_err(|error| format!("failed to locate benchmark executable: {error}"))?;
    let output = Command::new(current_executable)
        .arg("benchmark-compile-child")
        .arg(source_path)
        .output()
        .map_err(|error| format!("failed to run benchmark compile child: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "benchmark compile child exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("peak-RSS measurement was not UTF-8: {error}"))?;
    text.trim()
        .parse()
        .map_err(|error| format!("invalid peak-RSS measurement `{}`: {error}", text.trim()))
}

fn process_peak_rss_kib() -> Result<u64, String> {
    let status = fs::read_to_string("/proc/self/status")
        .map_err(|error| format!("failed to read Linux process memory status: {error}"))?;
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .ok_or_else(|| "Linux process memory status did not contain `VmHWM`".to_string())?;
    let value = line
        .split_ascii_whitespace()
        .nth(1)
        .ok_or_else(|| format!("malformed peak-RSS status line `{line}`"))?;
    value
        .parse()
        .map_err(|error| format!("invalid peak-RSS value `{value}`: {error}"))
}

fn measure_cargo_check(root: &Path, target_dir: &Path) -> Result<u128, String> {
    let started = Instant::now();
    let status = Command::new("cargo")
        .args(["check", "--workspace", "--all-targets"])
        .env("CARGO_TARGET_DIR", target_dir)
        .current_dir(root)
        .stdout(Stdio::null())
        .status()
        .map_err(|error| format!("failed to run benchmark cargo check: {error}"))?;
    if !status.success() {
        return Err(format!("benchmark cargo check exited with {status}"));
    }
    Ok(started.elapsed().as_millis())
}

fn read_budgets(root: &Path) -> Result<Budgets, String> {
    let path = root.join("xtask/benchmark-budgets.toml");
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("failed to read `{}`: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| format!("failed to parse `{}`: {error}", path.display()))
}

fn enforce_budgets(actual: Measurements, budget: Budgets) -> Result<(), String> {
    let mut failures = Vec::new();
    compare(
        &mut failures,
        "compile_wall_ms",
        actual.compile_wall_ms,
        u128::from(budget.compile_wall_ms),
    );
    compare(
        &mut failures,
        "compile_allocations",
        u128::from(actual.compile_allocations),
        u128::from(budget.compile_allocations),
    );
    compare(
        &mut failures,
        "compile_allocated_bytes",
        u128::from(actual.compile_allocated_bytes),
        u128::from(budget.compile_allocated_bytes),
    );
    compare(
        &mut failures,
        "compile_peak_rss_kib",
        u128::from(actual.compile_peak_rss_kib),
        u128::from(budget.compile_peak_rss_kib),
    );
    compare(
        &mut failures,
        "lsp_open_us",
        actual.lsp_open_us,
        u128::from(budget.lsp_open_us),
    );
    compare(
        &mut failures,
        "lsp_change_us",
        actual.lsp_change_us,
        u128::from(budget.lsp_change_us),
    );
    if let Some(value) = actual.clean_check_ms {
        compare(
            &mut failures,
            "clean_check_ms",
            value,
            u128::from(budget.clean_check_ms),
        );
    }
    if let Some(value) = actual.incremental_check_ms {
        compare(
            &mut failures,
            "incremental_check_ms",
            value,
            u128::from(budget.incremental_check_ms),
        );
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "benchmark budgets exceeded:\n{}",
            failures.join("\n")
        ))
    }
}

fn compare(failures: &mut Vec<String>, name: &str, actual: u128, budget: u128) {
    if actual > budget {
        failures.push(format!("  {name}: actual {actual}, budget {budget}"));
    }
}

fn print_measurements(value: Measurements) {
    println!("compile_wall_ms = {}", value.compile_wall_ms);
    println!("compile_allocations = {}", value.compile_allocations);
    println!(
        "compile_allocated_bytes = {}",
        value.compile_allocated_bytes
    );
    println!("compile_peak_rss_kib = {}", value.compile_peak_rss_kib);
    println!("lsp_open_us = {}", value.lsp_open_us);
    println!("lsp_change_us = {}", value.lsp_change_us);
    if let Some(ms) = value.clean_check_ms {
        println!("clean_check_ms = {ms}");
    }
    if let Some(ms) = value.incremental_check_ms {
        println!("incremental_check_ms = {ms}");
    }
}

/// Bumps the modification time of `path` so cargo treats its crate as dirty.
fn touch(path: &Path) -> Result<(), String> {
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now()))
        .map_err(|error| format!("failed to touch `{}`: {error}", path.display()))
}

fn median(samples: &mut [u128]) -> Result<u128, String> {
    samples.sort_unstable();
    samples
        .get(samples.len() / 2)
        .copied()
        .ok_or_else(|| "median requires at least one sample".to_string())
}

#[cfg(test)]
mod tests {
    use super::{Budgets, Measurements, enforce_budgets, median};

    #[test]
    fn median_ignores_outlier_samples() {
        assert_eq!(median(&mut [900, 10, 12, 11, 13]), Ok(12));
        assert!(median(&mut []).is_err());
    }

    #[test]
    fn budget_failures_name_the_regressed_measurement() {
        let budget = Budgets {
            compile_wall_ms: 1,
            compile_allocations: 1,
            compile_allocated_bytes: 1,
            compile_peak_rss_kib: 1,
            lsp_open_us: 1,
            lsp_change_us: 1,
            clean_check_ms: 1,
            incremental_check_ms: 1,
        };
        let actual = Measurements {
            compile_wall_ms: 2,
            compile_allocations: 0,
            compile_allocated_bytes: 0,
            compile_peak_rss_kib: 0,
            lsp_open_us: 0,
            lsp_change_us: 0,
            clean_check_ms: None,
            incremental_check_ms: None,
        };

        let Err(error) = enforce_budgets(actual, budget) else {
            panic!("an over-budget measurement must fail the gate");
        };
        assert!(error.contains("compile_wall_ms"));
    }
}
