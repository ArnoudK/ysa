//! Native C ABI checks: every C extern and every C export in a program must
//! have a C form on the target the program is compiled for.

use std::sync::Arc;

use ysa_diagnostics::Diagnostic;
use ysa_mir::{MirExport, MirModule, MirStruct};
use ysa_sema::{
    AbiKind, AggregateType, Decl, NativeCAggregateFields, ProcTypeParam, Type, TypedModule, Value,
    validate_native_c_entry_signature, validate_native_c_extern_proc_signature,
};
use ysa_target::{Target, TargetOs};

use crate::{Db, SourceProgram, mir_query, program_graph_query};

/// The C ABI errors in the program rooted at `source`, for `target`. The
/// program must lower to MIR, which holds the aggregate shapes the C forms
/// are computed from.
pub(crate) fn diagnostics(db: &dyn Db, source: SourceProgram, target: Target) -> Vec<Diagnostic> {
    let pipeline = mir_query(db, source);
    let Some(mir) = &pipeline.mir else {
        return Vec::new();
    };
    let graph = program_graph_query(db, source);
    let mut diagnostics = Vec::new();
    for module in &graph.modules {
        let first = diagnostics.len();
        check_externs(&module.typed, mir, target, &mut diagnostics);
        check_exports(&module.typed, mir, target, &mut diagnostics);
        let source_path = module.source.path(db);
        for diagnostic in &mut diagnostics[first..] {
            if diagnostic.source_path.is_none() {
                diagnostic.source_path = Some(source_path.clone());
            }
        }
    }
    diagnostics
}

fn check_externs(
    typed: &TypedModule,
    mir: &MirModule,
    target: Target,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for decl in &typed.module.decls {
        let Decl::Const(item) = decl else {
            continue;
        };
        let Some(Value::ExternProc { abi, ty, .. }) = item.value.const_value.as_ref() else {
            continue;
        };
        if !matches!(abi, AbiKind::C) {
            continue;
        }
        if let Err(message) = validate_native_c_extern_proc_signature(ty, target, |aggregate| {
            aggregate_fields(mir, aggregate)
        }) {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                message,
                Some(item.value.span),
            ));
        }
    }
}

fn check_exports(
    typed: &TypedModule,
    mir: &MirModule,
    target: Target,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for export in &typed.module.exports {
        let Some(Decl::Proc(proc)) = typed
            .module
            .decls
            .iter()
            .find(|decl| matches!(decl, Decl::Proc(proc) if proc.decl_id == export.decl_id))
        else {
            diagnostics.push(Diagnostic::invalid_export(
                format!("export `{}` has no procedure declaration", export.symbol),
                Some(export.reference_span),
            ));
            continue;
        };
        let Some(function) = mir
            .functions
            .iter()
            .find(|function| function.canonical_path == export.canonical_path)
        else {
            continue;
        };
        if target.os() == TargetOs::Windows && (export.weak || !export.aliases.is_empty()) {
            diagnostics.push(Diagnostic::unsupported_target_feature(
                "weak exports and export aliases are not implemented for Windows",
                Some(export.span),
            ));
        }
        if function.gc_enabled {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                format!(
                    "export `{}` may not use the YSA garbage collector",
                    export.symbol
                ),
                Some(export.span),
            ));
            continue;
        }
        let params = proc
            .params
            .iter()
            .map(|param| ProcTypeParam {
                name: param.binding.name.clone(),
                ty: param.binding.ty.clone(),
            })
            .collect::<Vec<_>>();
        if function
            .export
            .as_ref()
            .is_some_and(MirExport::enters_directly)
            && !params
                .iter()
                .map(|param| &param.ty)
                .chain(std::iter::once(&proc.return_type))
                .all(enters_directly_as)
        {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                format!(
                    "export `{}` is entered directly, without a C-ABI entry point, so its parameters and result must be scalars or pointers",
                    export.symbol
                ),
                Some(export.span),
            ));
            continue;
        }
        let ty = Type::Proc {
            params: params.into(),
            return_type: Arc::new(proc.return_type.clone()),
        };
        if let Err(message) = validate_native_c_entry_signature(&ty, target, |aggregate| {
            aggregate_fields(mir, aggregate)
        }) {
            diagnostics.push(Diagnostic::unsupported_native_c_extern_signature(
                format!("export `{}` {message}", export.symbol),
                Some(export.span),
            ));
        }
    }
}

fn aggregate_fields<'a>(
    mir: &'a MirModule,
    aggregate: &AggregateType,
) -> Option<NativeCAggregateFields<'a>> {
    mir.structs
        .get_aggregate(aggregate)
        .map(MirStruct::native_c_fields)
}

/// Whether a value of type `ty` has the same form in YSA's and C's calling
/// conventions, so it can cross into a procedure that C enters directly.
fn enters_directly_as(ty: &Type) -> bool {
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
