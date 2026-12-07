//! Shared runtime matrix: builds native fixtures for Linux and Windows in debug and release
//! profiles, exports them with a manifest, and runs them natively or through Wine.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use ysa_driver::{
    BackendKind, BuildProfile, LinkMode, NativeBuildOptions, NativeLinkOptions, NativeLlvmOptions,
    NativeToolchainOptions, build_native_executable,
};
use ysa_target::Target;

use crate::support::{TempDir, command_output_with_timeout, format_command, repo_root};

/// Fixtures under `tests/native/` that run on every matrix target.
const SHARED_FIXTURES: &[&str] = &[
    "allocators",
    "files",
    "directories",
    "network",
    "threads",
    "futures",
    "gc_ffi",
    "gc_blocking_io",
    "process_io",
    "common_io",
    "socket_options",
    "path_strings",
    "poll",
];

/// Fixtures stored outside `tests/native/`, as `(name, repository-relative source)`.
const EXTRA_FIXTURES: &[(&str, &str)] =
    &[("file_errors", "e2e/cases/stdlib/file_errors_hosted.ysa")];

/// Windows-only fixtures, as `(name, repository-relative source)`.
const WINDOWS_FIXTURES: &[(&str, &str)] = &[(
    "windows_services",
    "crates/ysa-driver/src/tests/windows/services.ysa",
)];

/// The fixture that receives its own executable path so it can spawn itself as a child.
const SELF_SPAWNING_FIXTURE: &str = "process_io";

/// Name of the exported Rust allocator runtime test binary.
const RUNTIME_TESTS: &str = "runtime-tests";

const PROFILES: [(&str, BuildProfile); 2] = [
    ("debug", BuildProfile::Dev),
    ("release", BuildProfile::Release),
];

const RUN_TIMEOUT: Duration = Duration::from_mins(1);

const MANIFEST: &str = "manifest.json";

#[derive(Debug, PartialEq, Eq)]
enum Mode {
    BuildAndRun,
    BuildOnly,
    RunOnly,
}

#[derive(Debug)]
struct Options {
    targets: Vec<Target>,
    mode: Mode,
    output: PathBuf,
}

/// One exported executable. `executable` is relative to the manifest directory so the
/// directory can be copied to another machine.
#[derive(Debug, Deserialize, Serialize)]
struct ManifestEntry {
    target: String,
    profile: String,
    name: String,
    executable: String,
    #[serde(default)]
    args: Vec<String>,
}

pub(super) fn run(args: Vec<String>) -> Result<(), String> {
    let options = parse_options(args)?;
    fs::create_dir_all(&options.output).map_err(|error| {
        format!(
            "failed to create native matrix output {}: {error}",
            options.output.display()
        )
    })?;
    if options.mode != Mode::RunOnly {
        build(&options)?;
    }
    if options.mode != Mode::BuildOnly {
        execute(&options)?;
    }
    Ok(())
}

fn parse_options(args: Vec<String>) -> Result<Options, String> {
    let mut targets = Vec::new();
    let mut mode = Mode::BuildAndRun;
    let mut output = None;
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--target" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--target`".to_string())?;
                let target = parse_matrix_target(&value)?;
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
            "--build-only" | "--run-only" if mode != Mode::BuildAndRun => {
                return Err("`--build-only` and `--run-only` are mutually exclusive".to_string());
            }
            "--build-only" => mode = Mode::BuildOnly,
            "--run-only" => mode = Mode::RunOnly,
            "--output" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--output`".to_string())?;
                output = Some(PathBuf::from(value));
            }
            other => return Err(format!("unknown native-matrix option `{other}`")),
        }
    }
    if targets.is_empty() {
        if cfg!(windows) {
            targets.push(Target::WINDOWS_X86_64);
        } else {
            targets.extend([Target::LINUX_X86_64, Target::WINDOWS_X86_64]);
        }
    }
    let output = match output {
        Some(path) if path.is_absolute() => path,
        Some(path) => env::current_dir()
            .map_err(|error| format!("failed to read the current directory: {error}"))?
            .join(path),
        None => repo_root()?.join("target/native-matrix"),
    };
    Ok(Options {
        targets,
        mode,
        output,
    })
}

fn parse_matrix_target(value: &str) -> Result<Target, String> {
    [Target::LINUX_X86_64, Target::WINDOWS_X86_64]
        .into_iter()
        .find(|target| target.config_name() == value)
        .ok_or_else(|| {
            format!(
                "unsupported native-matrix target `{value}`; use x86_64-linux or x86_64-windows"
            )
        })
}

fn fixtures_for(root: &Path, target: Target) -> Vec<(&'static str, PathBuf)> {
    let mut fixtures: Vec<(&'static str, PathBuf)> = SHARED_FIXTURES
        .iter()
        .map(|&name| (name, root.join("tests/native").join(format!("{name}.ysa"))))
        .collect();
    fixtures.extend(
        EXTRA_FIXTURES
            .iter()
            .map(|&(name, path)| (name, root.join(path))),
    );
    if target == Target::WINDOWS_X86_64 {
        fixtures.extend(
            WINDOWS_FIXTURES
                .iter()
                .map(|&(name, path)| (name, root.join(path))),
        );
    }
    fixtures
}

fn executable_name(name: &str, target: Target) -> String {
    match target.executable_extension() {
        Some(extension) if !extension.is_empty() => format!("{name}.{extension}"),
        _ => name.to_string(),
    }
}

fn build(options: &Options) -> Result<(), String> {
    let root = repo_root()?;
    let mut manifest = Vec::new();
    for &target in &options.targets {
        for (profile_name, profile) in PROFILES {
            for (name, source) in fixtures_for(&root, target) {
                let relative = format!(
                    "{}/{profile_name}/{}",
                    target.config_name(),
                    executable_name(name, target)
                );
                let executable = options.output.join(&relative);
                build_fixture(&source, target, profile, executable)?;
                manifest.push(ManifestEntry {
                    target: target.config_name().to_string(),
                    profile: profile_name.to_string(),
                    name: name.to_string(),
                    executable: relative,
                    args: Vec::new(),
                });
                println!("built {}/{profile_name}/{name}", target.config_name());
            }
            let relative = format!(
                "{}/{profile_name}/{}",
                target.config_name(),
                executable_name(RUNTIME_TESTS, target)
            );
            export_runtime_tests(&root, target, profile, &options.output.join(&relative))?;
            manifest.push(ManifestEntry {
                target: target.config_name().to_string(),
                profile: profile_name.to_string(),
                name: RUNTIME_TESTS.to_string(),
                executable: relative,
                args: vec!["--test-threads=10".to_string()],
            });
            println!(
                "built {}/{profile_name}/{RUNTIME_TESTS}",
                target.config_name()
            );
        }
    }
    let path = options.output.join(MANIFEST);
    let text = serde_json::to_string_pretty(&manifest)
        .map_err(|error| format!("failed to serialize the native matrix manifest: {error}"))?;
    fs::write(&path, text + "\n")
        .map_err(|error| format!("failed to write {}: {error}", path.display()))
}

fn build_fixture(
    source: &Path,
    target: Target,
    profile: BuildProfile,
    executable: PathBuf,
) -> Result<(), String> {
    if let Some(parent) = executable.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
    }
    let source_text = source
        .to_str()
        .ok_or_else(|| format!("non-utf8 path {}", source.display()))?;
    build_native_executable(
        source_text,
        &NativeBuildOptions {
            target,
            link_mode: LinkMode::Libc,
            output_path: Some(executable),
            backend: BackendKind::Llvm,
            profile,
            llvm: NativeLlvmOptions::default(),
            toolchain: NativeToolchainOptions::default(),
            link: NativeLinkOptions::default(),
        },
    )
    .map(|_| ())
    .map_err(|error| {
        format!(
            "failed to build {} for {}: {error:?}",
            source.display(),
            target.config_name()
        )
    })
}

/// Builds the `ysa-alloc-runtime` unit tests for `target` and copies the test binary out.
fn export_runtime_tests(
    root: &Path,
    target: Target,
    profile: BuildProfile,
    destination: &Path,
) -> Result<(), String> {
    let mut command = Command::new("cargo");
    command
        .args(["test", "--locked", "-p", "ysa-alloc-runtime", "--target"])
        .arg(target.name())
        .args(["-j", "10", "--no-run", "--message-format=json"])
        .current_dir(root)
        .stderr(Stdio::inherit());
    if profile == BuildProfile::Release {
        command.arg("--release");
    }
    let rendered = format_command(&command);
    let output = command
        .output()
        .map_err(|error| format!("failed to run `{rendered}`: {error}"))?;
    if !output.status.success() {
        return Err(format!("command failed ({}): `{rendered}`", output.status));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|error| format!("`{rendered}` printed non-UTF-8 output: {error}"))?;
    let executables = test_executables(&stdout)?;
    let [executable] = executables.as_slice() else {
        return Err(format!(
            "expected one runtime test executable from `{rendered}`, found {executables:?}"
        ));
    };
    fs::copy(executable, destination).map_err(|error| {
        format!(
            "failed to copy {executable} to {}: {error}",
            destination.display()
        )
    })?;
    Ok(())
}

/// Returns the test executables reported in cargo's `--message-format=json` output.
fn test_executables(messages: &str) -> Result<Vec<String>, String> {
    let mut executables = Vec::new();
    for line in messages.lines() {
        let message: serde_json::Value = serde_json::from_str(line)
            .map_err(|error| format!("invalid cargo JSON message `{line}`: {error}"))?;
        if message["reason"] == "compiler-artifact"
            && message["profile"]["test"] == true
            && let Some(executable) = message["executable"].as_str()
        {
            executables.push(executable.to_string());
        }
    }
    Ok(executables)
}

fn execute(options: &Options) -> Result<(), String> {
    let path = options.output.join(MANIFEST);
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let manifest: Vec<ManifestEntry> = serde_json::from_str(&text)
        .map_err(|error| format!("failed to parse {}: {error}", path.display()))?;
    let mut selected = Vec::new();
    for entry in &manifest {
        let target = parse_matrix_target(&entry.target)?;
        if options.targets.contains(&target) {
            selected.push((target, entry));
        }
    }
    if selected.is_empty() {
        return Err(format!(
            "no artifacts in {} match the selected targets",
            path.display()
        ));
    }
    let work = TempDir::new("ysa-native-matrix")?;
    for &(target, entry) in &selected {
        run_entry(options, &work, target, entry)?;
        println!("passed {}/{}/{}", entry.target, entry.profile, entry.name);
    }
    println!("{} native runtime checks passed", selected.len());
    Ok(())
}

fn run_entry(
    options: &Options,
    work: &TempDir,
    target: Target,
    entry: &ManifestEntry,
) -> Result<(), String> {
    let executable = options.output.join(&entry.executable);
    let directory = work
        .path()
        .join(&entry.target)
        .join(&entry.profile)
        .join(&entry.name);
    fs::create_dir_all(&directory)
        .map_err(|error| format!("failed to create {}: {error}", directory.display()))?;
    let wine = uses_wine(target)?;
    let mut command = if wine {
        let mut command = Command::new("wine");
        command
            .arg(&executable)
            .env("WINEDEBUG", "-all")
            .env("WINEDLLOVERRIDES", "winedbg.exe=d")
            .env("WINEPREFIX", work.path().join("wine"));
        command
    } else {
        Command::new(&executable)
    };
    command.args(&entry.args).current_dir(&directory);
    if entry.name == SELF_SPAWNING_FIXTURE {
        command.arg(if wine {
            wine_path(&executable)?
        } else {
            executable.to_string_lossy().into_owned()
        });
    }
    if cfg!(windows) {
        command.env("YSA_REQUIRE_DIRECTORY_RENAME", "1");
    }
    let rendered = format_command(&command);
    let output = command_output_with_timeout(&mut command, RUN_TIMEOUT)
        .map_err(|error| format!("`{rendered}` failed: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "`{rendered}` failed ({})\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

/// Linux executables run only on a Linux host; Windows executables run natively on Windows
/// and through Wine elsewhere.
fn uses_wine(target: Target) -> Result<bool, String> {
    match target {
        Target::WINDOWS_X86_64 => Ok(!cfg!(windows)),
        Target::LINUX_X86_64 if cfg!(target_os = "linux") => Ok(false),
        other => Err(format!(
            "`{}` executables cannot run on this host",
            other.config_name()
        )),
    }
}

/// Maps an absolute host path to the path Wine exposes through its `Z:` drive.
fn wine_path(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("non-utf8 path {}", path.display()))?;
    if !path.is_absolute() {
        return Err(format!(
            "Wine path mapping requires an absolute path: {text}"
        ));
    }
    Ok(format!("Z:{}", text.replace('/', "\\")))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{test_executables, wine_path};

    #[test]
    fn wine_paths_use_the_z_drive_with_backslashes() {
        assert_eq!(
            wine_path(Path::new("/work/out/process_io.exe")),
            Ok("Z:\\work\\out\\process_io.exe".to_string())
        );
        assert!(wine_path(Path::new("relative.exe")).is_err());
    }

    #[test]
    fn test_executables_come_from_test_profile_artifacts() {
        let messages = concat!(
            r#"{"reason":"compiler-artifact","profile":{"test":false},"executable":null}"#,
            "\n",
            r#"{"reason":"compiler-artifact","profile":{"test":true},"executable":"/t/deps/rt-1"}"#,
            "\n",
            r#"{"reason":"build-finished","success":true}"#,
        );
        assert_eq!(
            test_executables(messages),
            Ok(vec!["/t/deps/rt-1".to_string()])
        );
    }
}
