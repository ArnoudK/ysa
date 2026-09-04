//! Copies the standard library beside release compiler binaries.

use std::{env, fs, io, path::Path};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=../../std");
    if env::var("PROFILE").as_deref() != Ok("release") {
        return Ok(());
    }
    let out_dir =
        env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("Cargo did not provide OUT_DIR"))?;
    let profile_dir = Path::new(&out_dir)
        .ancestors()
        .nth(3)
        .ok_or_else(|| io::Error::other("Cargo OUT_DIR has no profile directory"))?;
    copy_tree(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../std")
            .as_path(),
        &profile_dir.join("std"),
    )
}

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let destination = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}
