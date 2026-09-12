//! Typed ELF output metadata and executable startup linker policy.

use std::path::Path;

use crate::types::NativeBuildError;

pub(crate) fn shared_library_soname(
    output_path: &Path,
    configured: Option<&str>,
) -> Result<String, NativeBuildError> {
    let soname = match configured {
        Some(soname) => soname,
        None => output_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                NativeBuildError::Config(format!(
                    "shared output `{}` has no UTF-8 filename for its default soname",
                    output_path.display()
                ))
            })?,
    };
    if soname.is_empty()
        || soname == "."
        || soname == ".."
        || soname.contains('/')
        || soname.contains('\0')
    {
        return Err(NativeBuildError::Config(format!(
            "invalid shared-library soname `{soname}`; expected one non-empty filename"
        )));
    }
    Ok(soname.to_string())
}

pub(crate) fn validate_dynamic_linker(path: &Path) -> Result<(), NativeBuildError> {
    if !path.is_absolute() {
        return Err(NativeBuildError::Config(format!(
            "dynamic linker `{}` must be an absolute path in the target filesystem",
            path.display()
        )));
    }
    let value = path.to_str().ok_or_else(|| {
        NativeBuildError::Config(format!(
            "dynamic linker path `{}` must be valid UTF-8",
            path.display()
        ))
    })?;
    if value.contains('\0') {
        return Err(NativeBuildError::Config(
            "dynamic linker path cannot contain a null byte".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{shared_library_soname, validate_dynamic_linker};
    use crate::types::NativeBuildError;
    use std::path::Path;

    #[test]
    fn shared_library_soname_defaults_to_output_filename() {
        let Ok(soname) = shared_library_soname(Path::new("out/libdemo.so.1.2"), None) else {
            panic!("default shared-library soname was rejected");
        };
        assert_eq!(soname, "libdemo.so.1.2");
    }

    #[test]
    fn linker_metadata_rejects_paths_where_target_filenames_are_required() {
        assert!(matches!(
            shared_library_soname(Path::new("out/libdemo.so"), Some("bad/libdemo.so")),
            Err(NativeBuildError::Config(message)) if message.contains("soname")
        ));
        assert!(matches!(
            validate_dynamic_linker(Path::new("lib/loader.so")),
            Err(NativeBuildError::Config(message)) if message.contains("absolute path")
        ));
    }
}
