//! The single CI gate: every check the workflow runs, in order, stopping at the first failure.

use std::{
    process::Command,
    time::{Duration, Instant},
};

use crate::support::run_in_repo;

/// Fixed seeds keep the fuzz smoke runs reproducible; a failure names its seed and iteration.
const FRONT_END_FUZZ_SEED: &str = "6436483183887043162";
const FRONT_END_FUZZ_ITERATIONS: &str = "200";
const MIR_FUZZ_SEED: &str = "6436483183887043162";
const MIR_FUZZ_ITERATIONS: &str = "2000";

const KERNEL_GC_MANIFEST: &str = "crates/ysa-kernel-gc-runtime/Cargo.toml";
const KERNEL_GC_TARGET_DIR: &str = "target/kernel-gc-runtime-ci";

struct Step {
    name: &'static str,
    run: fn() -> Result<(), String>,
}

const STEPS: &[Step] = &[
    Step {
        name: "fmt",
        run: || cargo(&["fmt", "--all", "--check"]),
    },
    Step {
        name: "ysa fmt",
        run: ysa_fmt,
    },
    Step {
        name: "clippy",
        run: || {
            cargo(&[
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ])
        },
    },
    Step {
        name: "test",
        run: || cargo(&["test", "--workspace", "--locked", "--no-fail-fast"]),
    },
    Step {
        name: "e2e",
        run: || crate::e2e::run(Vec::new()),
    },
    Step {
        name: "std tests",
        run: std_tests,
    },
    Step {
        name: "native tests",
        run: native_tests,
    },
    Step {
        name: "fuzz-front-end",
        run: || {
            crate::fuzz::run_front_end(strings(&[
                "--iterations",
                FRONT_END_FUZZ_ITERATIONS,
                "--seed",
                FRONT_END_FUZZ_SEED,
            ]))
        },
    },
    Step {
        name: "fuzz-mir",
        run: || {
            crate::fuzz::run_mir(strings(&[
                "--iterations",
                MIR_FUZZ_ITERATIONS,
                "--seed",
                MIR_FUZZ_SEED,
            ]))
        },
    },
    Step {
        name: "fuzz-corpus",
        run: || crate::fuzz::run_corpus(Vec::new()),
    },
    Step {
        name: "kernel-gc-runtime clippy",
        run: || {
            cargo(&[
                "clippy",
                "--manifest-path",
                KERNEL_GC_MANIFEST,
                "--target-dir",
                KERNEL_GC_TARGET_DIR,
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ])
        },
    },
    Step {
        name: "kernel-gc-runtime build",
        run: || {
            cargo(&[
                "build",
                "--manifest-path",
                KERNEL_GC_MANIFEST,
                "--target-dir",
                KERNEL_GC_TARGET_DIR,
                "--locked",
            ])
        },
    },
];

pub(super) fn run(args: Vec<String>) -> Result<(), String> {
    if let Some(argument) = args.into_iter().next() {
        return Err(format!("unknown ci option `{argument}`"));
    }
    let started = Instant::now();
    for (index, step) in STEPS.iter().enumerate() {
        println!("==> ci [{}/{}] {}", index + 1, STEPS.len(), step.name);
        let step_started = Instant::now();
        (step.run)().map_err(|error| {
            format!(
                "ci step `{}` failed after {}: {error}",
                step.name,
                seconds(step_started.elapsed())
            )
        })?;
        println!(
            "==> ci [{}/{}] {} passed in {}",
            index + 1,
            STEPS.len(),
            step.name,
            seconds(step_started.elapsed())
        );
    }
    println!(
        "ci: all {} steps passed in {}",
        STEPS.len(),
        seconds(started.elapsed())
    );
    Ok(())
}

/// Builds and runs the `tests/native` fixtures for the host in debug and
/// release. The native matrix supports `x86_64` Linux and Windows hosts.
fn native_tests() -> Result<(), String> {
    let target = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-linux"
    } else if cfg!(all(windows, target_arch = "x86_64")) {
        "x86_64-windows"
    } else {
        return Err("the native test matrix runs on x86_64 Linux and Windows hosts".to_string());
    };
    crate::native_matrix::run(strings(&["--target", target]))
}

/// Source trees whose `.ysa` files must already be in `ysa fmt` form. The e2e
/// cases and fuzz corpus are left out: e2e expectations quote line and column
/// positions, and the corpus holds deliberately malformed input.
const FORMATTED_SOURCE_TREES: &[&str] = &["std", "examples", "tests/native", "crates"];

/// Checks that every `.ysa` file in [`FORMATTED_SOURCE_TREES`] is unchanged by
/// the formatter, naming each file that is not.
fn ysa_fmt() -> Result<(), String> {
    let root = crate::support::repo_root()?;
    let mut files = Vec::new();
    for tree in FORMATTED_SOURCE_TREES {
        collect_ysa_files(&root.join(tree), &mut files)?;
    }
    files.sort();
    let mut problems = Vec::new();
    for file in &files {
        let display = file
            .strip_prefix(&root)
            .unwrap_or(file)
            .display()
            .to_string();
        let source = std::fs::read_to_string(file)
            .map_err(|error| format!("failed to read {display}: {error}"))?;
        match ysa_format::format_source(&source) {
            Ok(formatted) if formatted == source => {}
            Ok(_) => problems.push(format!("{display}: not formatted; run `ysa fmt {display}`")),
            Err(ysa_format::FormatError::Parse(diagnostics)) => {
                let source_file = ysa_diagnostics::SourceFile::new(display.clone(), source);
                for diagnostic in diagnostics {
                    let location = diagnostic
                        .span
                        .map_or_else(|| display.clone(), |span| source_file.display_span(span));
                    problems.push(format!("{location}: {}", diagnostic.message));
                }
            }
        }
    }
    if problems.is_empty() {
        println!("ysa fmt: {} files are formatted", files.len());
        return Ok(());
    }
    Err(problems.join("\n"))
}

fn collect_ysa_files(
    directory: &std::path::Path,
    files: &mut Vec<std::path::PathBuf>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(directory)
        .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
    for entry in entries {
        let path = entry
            .map_err(|error| format!("failed to read {}: {error}", directory.display()))?
            .path();
        if path.is_dir() {
            collect_ysa_files(&path, files)?;
        } else if path.extension().is_some_and(|extension| extension == "ysa") {
            files.push(path);
        }
    }
    Ok(())
}

/// Runs `ysa test` on every file in `std/tests`. The standard library has no
/// `build.ysa`, so each file is named explicitly and runs its own tests.
fn std_tests() -> Result<(), String> {
    let directory = crate::support::repo_root()?.join("std").join("tests");
    let entries = std::fs::read_dir(&directory)
        .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|error| format!("failed to read {}: {error}", directory.display()))?
            .path();
        if path.extension().is_some_and(|extension| extension == "ysa") {
            files.push(path);
        }
    }
    files.sort();
    if files.is_empty() {
        return Err(format!("{} has no test files", directory.display()));
    }
    for file in files {
        run_in_repo(
            Command::new("cargo")
                .args(["run", "--locked", "--quiet", "-p", "ysa-cli", "--", "test"])
                .arg(&file),
        )?;
    }
    Ok(())
}

fn cargo(args: &[&str]) -> Result<(), String> {
    run_in_repo(Command::new("cargo").args(args))
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(ToString::to_string).collect()
}

fn seconds(duration: Duration) -> String {
    format!("{:.1}s", duration.as_secs_f64())
}
