//! Native object-cache paths and stable cache keys.

use std::path::{Path, PathBuf};

use crate::{
    build::StartupMode,
    config::resolve_project_manifest_if_present,
    types::{CompileOutput, NativeBuildError, NativeBuildOptions, NativeLlvmOptions},
};

const NATIVE_OBJECT_CACHE_SCHEMA: u32 = 5;

pub(crate) fn native_object_cache_dir(
    input_path: &str,
) -> Result<Option<PathBuf>, NativeBuildError> {
    Ok(resolve_project_manifest_if_present(Path::new(input_path))?
        .and_then(|project| project.manifest_path.parent().map(Path::to_path_buf))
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
    let root = output.db.source(output.source_id);
    bytes.extend_from_slice(b" root=");
    bytes.extend_from_slice(root.path.as_bytes());
    bytes.push(0);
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
