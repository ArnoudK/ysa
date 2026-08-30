//! Computes the compiler source identity used by the native object cache.

use std::{env, fs, io, path::Path, path::PathBuf, process::Command};

const COMPILER_INPUTS: &[&str] = &[
    "build.rs",
    "src",
    "../../Cargo.lock",
    "../../Cargo.toml",
    "../ysa-backend-llvm/Cargo.toml",
    "../ysa-backend-llvm/src",
    "../ysa-db/Cargo.toml",
    "../ysa-db/src",
    "../ysa-diagnostics/Cargo.toml",
    "../ysa-diagnostics/src",
    "../ysa-mir/Cargo.toml",
    "../ysa-mir/src",
    "../ysa-midend/Cargo.toml",
    "../ysa-midend/src",
    "../ysa-sema/Cargo.toml",
    "../ysa-sema/src",
    "../ysa-syntax/Cargo.toml",
    "../ysa-syntax/src",
    "../ysa-target/Cargo.toml",
    "../ysa-target/src",
];

fn main() -> io::Result<()> {
    let mut hash = 0xcbf2_9ce4_8422_2325;
    for input in COMPILER_INPUTS {
        hash_path(Path::new(input), &mut hash)?;
    }
    hash_llvm_installation(&mut hash)?;
    println!("cargo::rustc-env=YSA_COMPILER_BUILD_ID={hash:016x}");
    Ok(())
}

fn hash_llvm_installation(hash: &mut u64) -> io::Result<()> {
    println!("cargo::rerun-if-env-changed=LLVM_SYS_221_PREFIX");
    println!("cargo::rerun-if-env-changed=PATH");
    let llvm_config = env::var_os("LLVM_SYS_221_PREFIX").map_or_else(
        || PathBuf::from("llvm-config"),
        |prefix| PathBuf::from(prefix).join("bin/llvm-config"),
    );
    let identity = llvm_config_output(
        &llvm_config,
        &["--version", "--libdir", "--host-target", "--targets-built"],
    )?;
    hash_bytes(hash, &identity);
    let libraries = llvm_config_output(&llvm_config, &["--link-shared", "--libfiles"])?;
    for library in String::from_utf8_lossy(&libraries).split_whitespace() {
        let path = Path::new(library);
        println!("cargo::rerun-if-changed={}", path.display());
        hash_bytes(hash, path.as_os_str().as_encoded_bytes());
        let metadata = fs::metadata(path)?;
        hash_bytes(hash, &metadata.len().to_le_bytes());
        if let Ok(modified) = metadata.modified()
            && let Ok(duration) = modified.duration_since(std::time::UNIX_EPOCH)
        {
            hash_bytes(hash, &duration.as_nanos().to_le_bytes());
        }
    }
    Ok(())
}

fn llvm_config_output(llvm_config: &Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let output = Command::new(llvm_config).args(args).output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{} {} failed: {}",
            llvm_config.display(),
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(output.stdout)
}

fn hash_path(path: &Path, hash: &mut u64) -> io::Result<()> {
    println!("cargo::rerun-if-changed={}", path.display());
    hash_bytes(hash, path.to_string_lossy().as_bytes());
    if path.is_dir() {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            hash_path(&entry.path(), hash)?;
        }
    } else {
        hash_bytes(hash, &fs::read(path)?);
    }
    Ok(())
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash = (*hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
}
