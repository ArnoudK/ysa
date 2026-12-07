//! Native ABI validation and backend failure attribution.

use std::{fs, path::Path, sync::Arc};

use ysa_backend_llvm::{BackendError, BackendFailure};
use ysa_db::Database;
use ysa_diagnostics::{Diagnostic, SourceFile};
use ysa_mir::MirModule;
use ysa_sema::{
    AbiKind, NativeCAggregateFields, ProcTypeParam, Type, TypedModule, Value,
    validate_native_c_extern_proc_signature,
};
use ysa_target::Target;

use crate::{
    source_diagnostic::{SourceDiagnostic, locate_in_database},
    types::NativeBuildError,
};

pub(crate) fn validate_native_c_extern_signatures(
    db: &Database,
    source_ids: &[ysa_db::SourceId],
    target: Target,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    for source_id in source_ids {
        let first_source_diagnostic = diagnostics.len();
        let source_path = db.source(*source_id).path;
        let typed = db.typed_module(*source_id).value;
        let mir_result = db.mir(*source_id);
        let Some(mir) = mir_result.value else {
            diagnostics.extend(
                mir_result
                    .diagnostics
                    .into_iter()
                    .map(|diagnostic| diagnostic.with_source_path(source_path.clone())),
            );
            continue;
        };
        if target.os() == ysa_target::TargetOs::Windows {
            for function in &mir.functions {
                if let Some(export) = &function.export
                    && (export.weak || !export.aliases.is_empty())
                {
                    diagnostics.push(Diagnostic::unsupported_target_feature(
                        "weak exports and export aliases are not implemented for Windows",
                        Some(export.span),
                    ));
                }
            }
        }
        diagnostics.extend(validate_native_extern_declarations(&typed, &mir, target));
        diagnostics.extend(validate_native_exports(&typed, &mir, target));
        for diagnostic in &mut diagnostics[first_source_diagnostic..] {
            if diagnostic.source_path.is_none() {
                diagnostic.source_path = Some(source_path.clone());
            }
        }
    }

    diagnostics
}

fn validate_native_extern_declarations(
    typed: &TypedModule,
    mir: &MirModule,
    target: Target,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for decl in &typed.module.decls {
        let ysa_sema::Decl::Const(item) = decl else {
            continue;
        };
        let Some(Value::ExternProc { abi, ty, .. }) = item.value.const_value.as_ref() else {
            continue;
        };
        if !matches!(abi, AbiKind::C) {
            continue;
        }
        if let Err(message) = validate_native_c_extern_proc_signature(ty, target, |aggregate| {
            mir.structs
                .get_aggregate(aggregate)
                .map(|shape| match shape.kind {
                    ysa_mir::MirAggregateKind::Union => NativeCAggregateFields::Union,
                    _ => NativeCAggregateFields::Struct(&shape.field_types),
                })
        }) {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                message,
                Some(item.value.span),
            ));
        }
    }
    diagnostics
}

fn validate_native_exports(
    typed: &TypedModule,
    mir: &MirModule,
    target: Target,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for export in &typed.module.exports {
        let Some(ysa_sema::Decl::Proc(proc)) = typed.module.decls.iter().find(
            |decl| matches!(decl, ysa_sema::Decl::Proc(proc) if proc.decl_id == export.decl_id),
        ) else {
            diagnostics.push(Diagnostic::invalid_export(
                format!("export `{}` has no procedure declaration", export.symbol),
                Some(export.reference_span),
            ));
            continue;
        };
        let ty = Type::Proc {
            params: proc
                .params
                .iter()
                .map(|param| ProcTypeParam {
                    name: param.binding.name.clone(),
                    ty: param.binding.ty.clone(),
                })
                .collect(),
            return_type: Arc::new(proc.return_type.clone()),
        };
        if !export_definition_type_supported(&ty) {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                format!(
                    "export `{}` uses a by-value type that native C function definitions do not support",
                    export.symbol
                ),
                Some(export.span),
            ));
            continue;
        }
        let gc_enabled = mir
            .functions
            .iter()
            .find(|function| function.canonical_path == export.canonical_path)
            .is_some_and(|function| function.gc_enabled);
        if gc_enabled {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                format!(
                    "export `{}` may not use the YSA garbage collector",
                    export.symbol
                ),
                Some(export.span),
            ));
            continue;
        }
        if let Err(message) = validate_native_c_extern_proc_signature(&ty, target, |aggregate| {
            mir.structs
                .get_aggregate(aggregate)
                .map(|shape| match shape.kind {
                    ysa_mir::MirAggregateKind::Union => NativeCAggregateFields::Union,
                    _ => NativeCAggregateFields::Struct(&shape.field_types),
                })
        }) {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                format!("export `{}` {message}", export.symbol),
                Some(export.span),
            ));
        }
    }
    diagnostics
}

fn export_definition_type_supported(ty: &Type) -> bool {
    match ty {
        Type::Unit
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::USize
        | Type::ISize
        | Type::F32
        | Type::F64
        | Type::Pointer { .. }
        | Type::UnknownArray { .. } => true,
        Type::Proc {
            params,
            return_type,
        } => {
            params
                .iter()
                .all(|param| export_definition_value_type_supported(&param.ty))
                && (export_definition_value_type_supported(return_type)
                    || matches!(return_type.as_ref(), Type::Aggregate(_)))
        }
        _ => false,
    }
}

fn export_definition_value_type_supported(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Unit
            | Type::Bool
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::USize
            | Type::ISize
            | Type::F32
            | Type::F64
            | Type::Pointer { .. }
            | Type::UnknownArray { .. }
    )
}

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
