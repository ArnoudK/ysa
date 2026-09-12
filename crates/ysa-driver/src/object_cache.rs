//! Native object-cache paths and stable cache keys.

use std::path::{Path, PathBuf};
use std::{
    fs,
    io::{ErrorKind, Write},
};

use crate::{
    build::StartupMode,
    config::resolve_project_if_present,
    types::{CompileOutput, NativeBuildError, NativeBuildOptions, NativeLlvmOptions},
};

const NATIVE_OBJECT_CACHE_SCHEMA: u32 = 7;

/// Publishes an object atomically using an exclusively created temporary file.
pub(crate) fn publish_cached_object(
    cache_path: &Path,
    object: &[u8],
) -> Result<(), NativeBuildError> {
    for attempt in 0..u64::MAX {
        let temporary =
            cache_path.with_extension(format!("{}.{}.tmp", std::process::id(), attempt));
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        let result = file.write_all(object);
        drop(file);
        let result = result.and_then(|()| fs::rename(&temporary, cache_path));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        return result.map_err(NativeBuildError::from);
    }
    Err(NativeBuildError::Config(format!(
        "cannot reserve a temporary cache file for {}",
        cache_path.display()
    )))
}

pub(crate) fn native_object_cache_dir(
    input_path: &str,
) -> Result<Option<PathBuf>, NativeBuildError> {
    Ok(resolve_project_if_present(Path::new(input_path))?
        .and_then(|project| project.script_path.parent().map(Path::to_path_buf))
        .map(|project_dir| project_dir.join(".ysa/cache/objects")))
}

pub(crate) fn native_build_cache_key(
    output: &CompileOutput,
    options: &NativeBuildOptions,
    llvm: &NativeLlvmOptions,
    startup_mode: StartupMode,
) -> u128 {
    let mut bytes = format!(
        "ysa={} compiler={} cache_schema={NATIVE_OBJECT_CACHE_SCHEMA} target={:?} backend={:?} profile={:?} link={:?} startup={startup_mode:?} llvm={llvm:?}",
        env!("CARGO_PKG_VERSION"),
        env!("YSA_COMPILER_BUILD_ID"),
        options.target,
        options.backend,
        options.profile,
        options.link_mode,
    )
    .into_bytes();
    bytes.extend_from_slice(
        format!(" checks={:?}", output.db.build_checks(output.source_id)).as_bytes(),
    );
    let root = output.db.source(output.source_id);
    bytes.extend_from_slice(b" root=");
    bytes.extend_from_slice(root.path.as_bytes());
    bytes.push(0);
    if let Some(name) = output.db.selected_test_name(output.source_id) {
        bytes.extend_from_slice(b" test=");
        bytes.extend_from_slice(name.as_bytes());
    }
    bytes.push(0xff);
    for id in &output.source_ids {
        bytes.extend_from_slice(output.db.source_origin_path(*id).as_bytes());
        bytes.push(0xff);
    }
    let mut sources = output
        .source_ids
        .iter()
        .map(|source_id| output.db.source(*source_id))
        .collect::<Vec<_>>();
    sources.sort_by(|left, right| left.path.cmp(&right.path));
    for source in sources {
        bytes.extend_from_slice(source.path.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(source.text.as_bytes());
        bytes.push(0xff);
    }
    stable_hash_bytes(&bytes)
}

pub(crate) fn stable_hash_bytes(bytes: &[u8]) -> u128 {
    bytes
        .iter()
        .fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, |hash, byte| {
            (hash ^ u128::from(*byte)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
        })
}
