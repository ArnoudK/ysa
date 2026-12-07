use super::{
    AggregateKey, ForSource, FunctionIds, HashMap, ParamMode, RuntimeProc, SemanticModule,
    StructLoweringInfo, StructLoweringTable, Type,
};

pub(super) fn collect_mir_lowering_inputs<'a>(
    modules: impl IntoIterator<Item = &'a SemanticModule>,
    export_module_id: ysa_sema::ModuleId,
) -> Result<(StructLoweringTable, Vec<RuntimeProc<'a>>), super::MirLowerError> {
    let mut struct_info = StructLoweringTable::default();
    let mut procs = Vec::new();
    for module in modules {
        for decl in &module.decls {
            match decl {
                ysa_sema::Decl::Struct(item) => {
                    let mut field_names = Vec::with_capacity(item.fields.len());
                    let mut field_types = Vec::with_capacity(item.fields.len());
                    let mut field_indices = HashMap::with_capacity(item.fields.len());
                    for (index, field) in item.fields.iter().enumerate() {
                        let source_path = match &module.module_key {
                            ysa_sema::ModuleKey::SourcePath(path) => Some(path.as_ref()),
                            _ => None,
                        };
                        field_indices.insert(
                            field.name.clone(),
                            super::try_index_u32(
                                index,
                                "MIR struct field arena",
                                source_path,
                                Some(field.definition_span),
                                None,
                            )?,
                        );
                        field_names.push(field.name.clone());
                        field_types.push(field.ty.clone());
                    }
                    struct_info.insert(
                        AggregateKey {
                            module: item.canonical_path.module.clone(),
                            decl_id: item.decl_id,
                            generated_identity: item.generated_identity.clone(),
                        },
                        item.generated_identity.clone(),
                        StructLoweringInfo {
                            name: item.name.to_string(),
                            kind: item.kind,
                            field_names,
                            field_types,
                            field_indices,
                        },
                    );
                }
                ysa_sema::Decl::Proc(proc) if proc_is_runtime_lowerable(proc) => {
                    if !is_mir_lowerable_type(&proc.return_type) {
                        let path = match &proc.canonical_path.module {
                            ysa_sema::ModuleKey::SourcePath(path) => Some(path.as_ref()),
                            _ => None,
                        };
                        return Err(super::lower_error(
                            path,
                            Some(proc.source_name.span),
                            Some(proc.name.as_ref()),
                            "runtime procedure return type cannot be lowered to MIR",
                        ));
                    }
                    procs.push(RuntimeProc {
                        module_id: module.module_id,
                        proc,
                        export: if module.module_id == export_module_id {
                            module
                                .exports
                                .iter()
                                .find(|export| export.decl_id == proc.decl_id)
                        } else {
                            None
                        },
                    });
                }
                ysa_sema::Decl::Protocol(_)
                | ysa_sema::Decl::Const(_)
                | ysa_sema::Decl::Proc(_) => {}
            }
        }
    }
    Ok((struct_info, procs))
}

pub(super) fn collect_function_ids(
    procs: &[RuntimeProc<'_>],
    source_path: Option<&str>,
) -> Result<FunctionIds, super::MirLowerError> {
    FunctionIds::for_proc_index(procs, source_path)
}

pub(super) fn collect_runtime_proc_param_types(
    procs: &[RuntimeProc<'_>],
) -> Vec<std::sync::Arc<[Type]>> {
    procs
        .iter()
        .map(|proc| {
            proc.proc
                .params
                .iter()
                .filter(|param| param.mode == ysa_sema::ParamMode::Runtime)
                .map(|param| param.binding.ty.clone())
                .collect()
        })
        .collect()
}

pub(super) fn proc_is_runtime_lowerable(proc: &ysa_sema::ProcDecl) -> bool {
    !proc.comptime
        && proc
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && !proc.return_type.is_compile_time_only()
}

pub(super) fn is_mir_lowerable_type(ty: &Type) -> bool {
    match ty {
        Type::Unknown => false,
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element)
        | Type::Atomic(element) => is_mir_lowerable_type(element),
        Type::ErrorUnion { error, payload } => {
            is_mir_lowerable_type(error) && is_mir_lowerable_type(payload)
        }
        Type::Pointer { pointee, .. } => is_mir_lowerable_type(pointee),
        Type::Proc {
            params,
            return_type,
        } => {
            params.iter().all(|param| is_mir_lowerable_type(&param.ty))
                && is_mir_lowerable_type(return_type)
        }
        other => !other.is_compile_time_only(),
    }
}

pub(super) fn for_stmt_is_mir_lowerable(statement: &ysa_sema::ForStmt) -> bool {
    match &statement.source {
        ForSource::Slice { value, element_ty } => {
            is_mir_lowerable_type(&value.ty)
                && is_mir_lowerable_type(element_ty)
                && statement
                    .bindings
                    .iter()
                    .all(|binding| is_mir_lowerable_type(&binding.ty))
        }
        ForSource::Range { start, end, ty, .. } => {
            is_mir_lowerable_type(&start.ty)
                && is_mir_lowerable_type(&end.ty)
                && is_mir_lowerable_type(ty)
                && statement
                    .bindings
                    .iter()
                    .all(|binding| is_mir_lowerable_type(&binding.ty))
        }
    }
}

impl super::FunctionLowerer<'_, '_> {
    pub(super) fn require_runtime_type(
        &self,
        ty: &Type,
        span: ysa_diagnostics::Span,
    ) -> Result<(), super::MirLowerError> {
        if is_mir_lowerable_type(ty) {
            Ok(())
        } else {
            Err(self.error(
                Some(span),
                format!(
                    "runtime value has a type that cannot be lowered to MIR: `{}`",
                    ty.display()
                ),
            ))
        }
    }
}
