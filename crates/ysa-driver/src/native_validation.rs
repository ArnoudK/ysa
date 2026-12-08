//! Backend failure attribution and validation of lowered MIR.

use std::{fs, path::Path, sync::Arc};

use ysa_backend_llvm::{BackendError, BackendFailure};
use ysa_db::Database;
use ysa_diagnostics::{Diagnostic, SourceFile};
use ysa_mir::MirModule;

use crate::{
    source_diagnostic::{SourceDiagnostic, locate_in_database},
    types::NativeBuildError,
};

pub(crate) fn validated_mir(
    db: &Database,
    source_id: ysa_db::SourceId,
) -> Result<std::sync::Arc<MirModule>, NativeBuildError> {
    let result = db.mir(source_id);
    result.value.ok_or_else(|| {
        NativeBuildError::Diagnostics(locate_in_database(db, source_id, result.diagnostics))
    })
}

/// Preserves the failing module's LLVM IR next to `object_path` and attributes the failure to
/// its source. `source` is the module being lowered, or the file the backend named.
pub(crate) fn persist_backend_failure(
    failure: BackendFailure,
    object_path: &Path,
    source: Option<Arc<SourceFile>>,
) -> NativeBuildError {
    let (llvm_ir_path, llvm_ir_write_error) = match failure.llvm_ir {
        Some(llvm_ir) => {
            let path = object_path.with_extension("ll");
            match fs::write(&path, llvm_ir) {
                Ok(()) => (Some(path), None),
                Err(error) => (None, Some(error)),
            }
        }
        None => (None, None),
    };
    let location = (failure.span.is_some() || failure.source_path.is_some()).then(|| {
        let mut diagnostic =
            Diagnostic::invalid_mir(backend_error_message(&failure.error), failure.span);
        diagnostic.source_path = failure.source_path;
        Box::new(SourceDiagnostic {
            source: diagnostic.span.and(source),
            diagnostic,
        })
    });
    NativeBuildError::Backend {
        error: failure.error,
        location,
        llvm_ir_path,
        llvm_ir_write_error,
    }
}

/// Selects the source a backend failure points into: the file the backend named, otherwise
/// the module that was being lowered.
pub(crate) fn backend_failure_source(
    db: &Database,
    module: ysa_db::SourceId,
    failure: &BackendFailure,
) -> Option<Arc<SourceFile>> {
    failure.span?;
    let source_id = failure
        .source_path
        .as_deref()
        .and_then(|path| db.source_id_for_origin(path))
        .unwrap_or(module);
    Some(Arc::new(db.source(source_id)))
}

fn backend_error_message(error: &BackendError) -> String {
    match error {
        BackendError::Unsupported(message)
        | BackendError::InvalidMir(message)
        | BackendError::Llvm(message) => message.clone(),
        BackendError::Located { error, .. } => backend_error_message(error),
    }
}
