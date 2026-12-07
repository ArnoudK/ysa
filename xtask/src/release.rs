//! Reproducible native compiler bundle assembly.

use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use serde::Deserialize;

struct ToolchainPin {
    rust: String,
    llvm: String,
}

struct ReleaseOptions {
    target: String,
    rust_target: String,
    output: PathBuf,
}

pub(super) fn run(args: Vec<String>) -> Result<(), String> {
    let options = parse_options(args)?;
    verify_native_host(&options.target)?;
    let root = crate::support::repo_root()?;
    let pin = read_pin(&root)?;
    verify_toolchain(&pin)?;
    let bundle_name = format!("ysa-{}-{}", env!("CARGO_PKG_VERSION"), options.target);
    let staging = options.output.join(&bundle_name);
    let archive = options.output.join(format!("{bundle_name}.tar.gz"));
    let checksum = options.output.join(format!("{bundle_name}.tar.gz.sha256"));
    reject_existing_outputs(&staging, &archive, &checksum)?;

    build_compiler(&root, &options.rust_target)?;
    assemble_bundle(&root, &staging, &options, &pin)?;
    create_archive(&options.output, &bundle_name)?;
    write_checksum(&archive, &checksum)?;
    crate::release_validation::verify(&archive, &checksum, &bundle_name)?;
    println!("release bundle: {}", archive.display());
    println!("checksum: {}", checksum.display());
    println!("validation: checksum and bundle-local standard library passed");
    Ok(())
}

fn verify_native_host(target: &str) -> Result<(), String> {
    let expected = match target {
        "x86_64-linux" => "x86_64",
        "aarch64-linux" => "aarch64",
        _ => return Err(format!("unsupported release target `{target}`")),
    };
    if env::consts::OS != "linux" || env::consts::ARCH != expected {
        return Err(format!(
            "release bundle `{target}` must be built on native Linux {expected}; host is {} {}",
            env::consts::OS,
            env::consts::ARCH
        ));
    }
    Ok(())
}

fn parse_options(args: Vec<String>) -> Result<ReleaseOptions, String> {
    let mut target = None;
    let mut output = PathBuf::from("dist");
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--target" => target = args.next(),
            "--output" => {
                output = PathBuf::from(
                    args.next()
                        .ok_or_else(|| "--output requires a directory".to_string())?,
                );
            }
            _ => return Err(format!("unknown release-bundle argument `{arg}`")),
        }
    }
    let target = target.ok_or_else(|| "release-bundle requires --target".to_string())?;
    let rust_target = match target.as_str() {
        "x86_64-linux" => "x86_64-unknown-linux-gnu",
        "aarch64-linux" => "aarch64-unknown-linux-gnu",
        _ => return Err(format!("unsupported release target `{target}`")),
    };
    Ok(ReleaseOptions {
        target,
        rust_target: rust_target.to_string(),
        output,
    })
}

#[derive(Deserialize)]
struct ReleasePin {
    llvm: String,
}

#[derive(Deserialize)]
struct RustToolchainFile {
    toolchain: RustToolchain,
}

#[derive(Deserialize)]
struct RustToolchain {
    channel: String,
}

/// Rust comes from `rust-toolchain.toml` (shared with development and CI);
/// LLVM comes from `release/toolchain.toml`.
fn read_pin(root: &Path) -> Result<ToolchainPin, String> {
    let rust: RustToolchainFile = read_toml(&root.join("rust-toolchain.toml"))?;
    let release: ReleasePin = read_toml(&root.join("release/toolchain.toml"))?;
    Ok(ToolchainPin {
        rust: rust.toolchain.channel,
        llvm: release.llvm,
    })
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let source = fs::read_to_string(path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    toml::from_str(&source).map_err(|error| format!("failed to parse {}: {error}", path.display()))
}

fn command_stdout(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("failed to run `{program}`: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "`{program}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_string())
        .map_err(|error| format!("`{program}` returned non-UTF-8 output: {error}"))
}

fn verify_toolchain(pin: &ToolchainPin) -> Result<(), String> {
    let rust = command_stdout("rustc", &["--version"])?;
    let rust_version = rust
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| format!("unrecognized rustc version `{rust}`"))?;
    if rust_version != pin.rust {
        return Err(format!(
            "release requires rustc {}, found {rust_version}",
            pin.rust
        ));
    }
    let llvm = command_stdout("llvm-config", &["--version"])?;
    if llvm != pin.llvm {
        return Err(format!("release requires LLVM {}, found {llvm}", pin.llvm));
    }
    Ok(())
}

fn reject_existing_outputs(paths: &Path, archive: &Path, checksum: &Path) -> Result<(), String> {
    for path in [paths, archive, checksum] {
        if path.exists() {
            return Err(format!(
                "release output already exists: {}; remove it explicitly before rebuilding",
                path.display()
            ));
        }
    }
    Ok(())
}

fn build_compiler(root: &Path, rust_target: &str) -> Result<(), String> {
    let status = Command::new("cargo")
        .current_dir(root)
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            rust_target,
            "-p",
            "ysa-cli",
        ])
        .status()
        .map_err(|error| format!("failed to build release compiler: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "release compiler build failed".to_string())
}

fn assemble_bundle(
    root: &Path,
    staging: &Path,
    options: &ReleaseOptions,
    pin: &ToolchainPin,
) -> Result<(), String> {
    let bin = staging.join("bin");
    let libexec = staging.join("libexec");
    let lib = staging.join("lib");
    let share = staging.join("share/ysa");
    fs::create_dir_all(&bin).map_err(display_io("create", &bin))?;
    fs::create_dir_all(&libexec).map_err(display_io("create", &libexec))?;
    fs::create_dir_all(&lib).map_err(display_io("create", &lib))?;
    fs::create_dir_all(&share).map_err(display_io("create", &share))?;
    let compiler = root
        .join("target")
        .join(&options.rust_target)
        .join("release/ysa");
    fs::copy(&compiler, libexec.join("ysa")).map_err(display_io("copy", &compiler))?;
    copy_llvm_library(&lib)?;
    copy_tree(&root.join("std"), &libexec.join("std"))?;
    copy_tree(&root.join("docs"), &share.join("docs"))?;
    write_launcher(&bin.join("ysa"))?;
    let manifest = format!(
        "version = \"{}\"\ntarget = \"{}\"\nrust = \"{}\"\nllvm = \"{}\"\n",
        env!("CARGO_PKG_VERSION"),
        options.target,
        pin.rust,
        pin.llvm
    );
    fs::write(staging.join("bundle.toml"), manifest)
        .map_err(display_io("write", &staging.join("bundle.toml")))?;
    Ok(())
}

fn copy_llvm_library(destination: &Path) -> Result<(), String> {
    let libdir = PathBuf::from(command_stdout("llvm-config", &["--libdir"])?);
    let names = command_stdout("llvm-config", &["--libnames"])?;
    let linked_name = names
        .split_whitespace()
        .next()
        .ok_or_else(|| "llvm-config returned no shared library name".to_string())?;
    let linked_path = libdir.join(linked_name);
    let source = fs::canonicalize(&linked_path)
        .map_err(|error| format!("failed to resolve {}: {error}", linked_path.display()))?;
    let file_name = source
        .file_name()
        .ok_or_else(|| format!("LLVM library has no file name: {}", source.display()))?;
    fs::copy(&source, destination.join(file_name))
        .map(|_| ())
        .map_err(display_io("copy", &source))
}

fn display_io<'a>(
    action: &'static str,
    path: &'a Path,
) -> impl FnOnce(std::io::Error) -> String + 'a {
    move |error| format!("failed to {action} {}: {error}", path.display())
}

fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(display_io("create", destination))?;
    let entries = fs::read_dir(source).map_err(display_io("read", source))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("failed to read {}: {error}", source.display()))?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        if entry
            .file_type()
            .map_err(display_io("inspect", &source_path))?
            .is_dir()
        {
            copy_tree(&source_path, &destination_path)?;
        } else {
            fs::copy(&source_path, &destination_path).map_err(display_io("copy", &source_path))?;
        }
    }
    Ok(())
}

fn write_launcher(path: &Path) -> Result<(), String> {
    let source = "#!/bin/sh\nset -eu\nROOT=$(CDPATH= cd -- \"$(dirname -- \"$0\")/..\" && pwd)\nexport LD_LIBRARY_PATH=\"$ROOT/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}\"\nexec \"$ROOT/libexec/ysa\" \"$@\"\n";
    fs::write(path, source).map_err(display_io("write", path))?;
    let mut permissions = fs::metadata(path)
        .map_err(display_io("inspect", path))?
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).map_err(display_io("chmod", path))
}

fn create_archive(output: &Path, bundle_name: &str) -> Result<(), String> {
    let archive_name = format!("{bundle_name}.tar.gz");
    let status = Command::new("tar")
        .current_dir(output)
        .args([
            "--sort=name",
            "--mtime=@0",
            "--owner=0",
            "--group=0",
            "--numeric-owner",
            "-czf",
            &archive_name,
            bundle_name,
        ])
        .env("GZIP", "-n")
        .status()
        .map_err(|error| format!("failed to create release archive: {error}"))?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| "release archive creation failed".to_string())
}

fn write_checksum(archive: &Path, destination: &Path) -> Result<(), String> {
    let archive_name = archive
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid archive path {}", archive.display()))?;
    let parent = archive
        .parent()
        .ok_or_else(|| format!("archive has no parent: {}", archive.display()))?;
    let checksum = command_stdout_in(parent, "sha256sum", &[archive_name])?;
    fs::write(destination, format!("{checksum}\n")).map_err(display_io("write", destination))
}

fn command_stdout_in(directory: &Path, program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .current_dir(directory)
        .args(args)
        .output()
        .map_err(|error| format!("failed to run `{program}`: {error}"))?;
    if !output.status.success() {
        return Err(format!("`{program}` failed while checksumming release"));
    }
    String::from_utf8(output.stdout)
        .map(|value| value.trim().to_string())
        .map_err(|error| format!("`{program}` returned non-UTF-8 output: {error}"))
}
