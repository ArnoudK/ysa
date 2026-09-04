//! Validation of completed release archives in an isolated installation layout.

use std::{env, fs, path::Path, process::Command};

pub(super) fn verify(archive: &Path, checksum: &Path, bundle_name: &str) -> Result<(), String> {
    verify_checksum(checksum)?;
    let extraction = create_extraction_directory(bundle_name)?;
    let validation = extract_and_check_bundle(archive, &extraction, bundle_name);
    let cleanup = fs::remove_dir_all(&extraction)
        .map_err(|error| format!("failed to remove {}: {error}", extraction.display()));
    match (validation, cleanup) {
        (Err(error), _) | (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn verify_checksum(checksum: &Path) -> Result<(), String> {
    let parent = checksum
        .parent()
        .ok_or_else(|| format!("checksum has no parent: {}", checksum.display()))?;
    let file_name = checksum
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid checksum path {}", checksum.display()))?;
    let output = Command::new("sha256sum")
        .current_dir(parent)
        .args(["--check", file_name])
        .output()
        .map_err(|error| format!("failed to verify {}: {error}", checksum.display()))?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "checksum verification failed for {}: {}{}{}",
        checksum.display(),
        stdout.trim(),
        if stdout.is_empty() || stderr.is_empty() {
            ""
        } else {
            ": "
        },
        stderr.trim()
    ))
}

fn create_extraction_directory(bundle_name: &str) -> Result<std::path::PathBuf, String> {
    let directory = env::temp_dir().join(format!(
        "ysa-release-verify-{}-{}",
        std::process::id(),
        bundle_name
    ));
    fs::create_dir(&directory).map_err(|error| {
        format!(
            "failed to create isolated release verification directory {}: {error}",
            directory.display()
        )
    })?;
    Ok(directory)
}

fn extract_and_check_bundle(
    archive: &Path,
    extraction: &Path,
    bundle_name: &str,
) -> Result<(), String> {
    let extract = Command::new("tar")
        .args(["-xzf"])
        .arg(archive)
        .args(["-C"])
        .arg(extraction)
        .status()
        .map_err(|error| format!("failed to extract {}: {error}", archive.display()))?;
    if !extract.success() {
        return Err(format!(
            "failed to extract release archive {}",
            archive.display()
        ));
    }

    let bundle = extraction.join(bundle_name);
    let fixture = extraction.join("std-discovery");
    fs::create_dir(&fixture)
        .map_err(|error| format!("failed to create {}: {error}", fixture.display()))?;
    let source = fixture.join("main.ysa");
    fs::write(
        &source,
        "std :: @import(\"std\")\nmain :: proc() u8 { return 0 }\n",
    )
    .map_err(|error| format!("failed to write {}: {error}", source.display()))?;

    let launcher = bundle.join("bin/ysa");
    let output = Command::new(&launcher)
        .current_dir(&fixture)
        .env_remove("YSA_STD_ROOT")
        .env_remove("LD_LIBRARY_PATH")
        .args(["check", "main.ysa"])
        .output()
        .map_err(|error| format!("failed to run extracted {}: {error}", launcher.display()))?;
    if !output.status.success() {
        return Err(format!(
            "extracted compiler failed bundle-local standard-library discovery: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let output = Command::new(&launcher)
        .current_dir(&fixture)
        .env_remove("YSA_STD_ROOT")
        .env_remove("LD_LIBRARY_PATH")
        .arg("lsp")
        .output()
        .map_err(|error| format!("failed to run extracted {}: {error}", launcher.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "extracted language server failed bundle-local standard-library discovery: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}
