use super::{
    AggregateKey, AggregateKind, AggregateType, AllocatorKind, Arc, Block, CompareOp, Constant,
    Expr, ExprKind, ForSource, FunctionIds, HashMap, LocalId, LocalIds, MirAggregateKind,
    MirStruct, MirStructTable, Operand, ParamMode, Place, PlaceProjections, Projection,
    RuntimeProc, Rvalue, SemaCompareOp, SemanticModule, Span, Stmt, StructLoweringInfo,
    StructLoweringTable, Type,
};

pub(super) fn local_id_for_name(local_ids: &LocalIds, name: &str) -> Result<LocalId, String> {
    local_ids
        .get(name)
        .ok_or_else(|| format!("local `{name}` was not registered before MIR lowering"))
}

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
                    procs.push(RuntimeProc {
                        module_id: module.module_id,
                        proc: proc.as_ref(),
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

pub(super) fn collect_gc_enabled_procs(
    procs: &[RuntimeProc<'_>],
    function_ids: &FunctionIds,
) -> Vec<bool> {
    let mut gc_enabled = procs
        .iter()
        .map(|proc| proc_uses_gc_directly(proc.proc))
        .collect::<Vec<_>>();

    let mut changed = true;
    while changed {
        changed = false;
        for (index, proc) in procs.iter().enumerate() {
            if gc_enabled[index] {
                continue;
            }
            if block_calls_gc_enabled(&proc.proc.body, function_ids, &gc_enabled) {
                gc_enabled[index] = true;
                changed = true;
            }
        }
    }

    gc_enabled
}

pub(super) fn collect_runtime_proc_param_types<'a>(
    procs: &[RuntimeProc<'a>],
) -> Vec<Vec<&'a Type>> {
    procs
        .iter()
        .map(|proc| {
            proc.proc
                .params
                .iter()
                .filter(|param| param.mode == ysa_sema::ParamMode::Runtime)
                .map(|param| &param.binding.ty)
                .collect()
        })
        .collect()
}

pub(super) fn proc_uses_gc_directly(proc: &ysa_sema::ProcDecl) -> bool {
    proc.params
        .iter()
        .any(|param| param.binding.ty.uses_gc_managed_refs())
        || proc.return_type.uses_gc_managed_refs()
        || block_uses_gc_directly(&proc.body)
}

pub(super) fn block_uses_gc_directly(block: &Block) -> bool {
    block.statements.iter().any(stmt_uses_gc_directly)
}

pub(super) fn stmt_uses_gc_directly(statement: &Stmt) -> bool {
    match statement {
        Stmt::Bind { value, .. } => expr_uses_gc_directly(value),
        Stmt::Assign { value, .. } | Stmt::Give { value, .. } => expr_uses_gc_directly(value),
        Stmt::Match { value, arms, .. } => {
            expr_uses_gc_directly(value)
                || arms.iter().any(|arm| block_uses_gc_directly(&arm.block))
        }
        Stmt::For(statement) => match &statement.source {
            ForSource::Slice { value, .. } => {
                expr_uses_gc_directly(value) || block_uses_gc_directly(&statement.body)
            }
            ForSource::Range { start, end, .. } => {
                expr_uses_gc_directly(start)
                    || expr_uses_gc_directly(end)
                    || block_uses_gc_directly(&statement.body)
            }
        },
        Stmt::While(statement) => {
            expr_uses_gc_directly(&statement.condition) || block_uses_gc_directly(&statement.body)
        }
        Stmt::Defer(block) => block_uses_gc_directly(block),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr_uses_gc_directly),
        Stmt::Discard(expr) | Stmt::Expr(expr) => expr_uses_gc_directly(expr),
        // Inline assembly is opaque to GC analysis; operands are scalar plain
        // data and cannot reference the collector directly.
        Stmt::Asm(_) | Stmt::Break { .. } | Stmt::Continue { .. } => false,
    }
}

pub(super) fn block_calls_gc_enabled(
    block: &Block,
    function_ids: &FunctionIds,
    gc_enabled: &[bool],
) -> bool {
    block
        .statements
        .iter()
        .any(|statement| stmt_calls_gc_enabled(statement, function_ids, gc_enabled))
}

pub(super) fn stmt_calls_gc_enabled(
    statement: &Stmt,
    function_ids: &FunctionIds,
    gc_enabled: &[bool],
) -> bool {
    match statement {
        Stmt::Asm(_) | Stmt::Break { .. } | Stmt::Continue { .. } => false,
        Stmt::Bind { value, .. } => expr_calls_gc_enabled(value, function_ids, gc_enabled),
        Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            expr_calls_gc_enabled(value, function_ids, gc_enabled)
        }
        Stmt::Match { value, arms, .. } => {
            expr_calls_gc_enabled(value, function_ids, gc_enabled)
                || arms
                    .iter()
                    .any(|arm| block_calls_gc_enabled(&arm.block, function_ids, gc_enabled))
        }
        Stmt::For(statement) => match &statement.source {
            ForSource::Slice { value, .. } => {
                expr_calls_gc_enabled(value, function_ids, gc_enabled)
                    || block_calls_gc_enabled(&statement.body, function_ids, gc_enabled)
            }
            ForSource::Range { start, end, .. } => {
                expr_calls_gc_enabled(start, function_ids, gc_enabled)
                    || expr_calls_gc_enabled(end, function_ids, gc_enabled)
                    || block_calls_gc_enabled(&statement.body, function_ids, gc_enabled)
            }
        },
        Stmt::While(statement) => {
            expr_calls_gc_enabled(&statement.condition, function_ids, gc_enabled)
                || block_calls_gc_enabled(&statement.body, function_ids, gc_enabled)
        }
        Stmt::Defer(block) => block_calls_gc_enabled(block, function_ids, gc_enabled),
        Stmt::Return { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_calls_gc_enabled(value, function_ids, gc_enabled)),
        Stmt::Discard(expr) | Stmt::Expr(expr) => {
            expr_calls_gc_enabled(expr, function_ids, gc_enabled)
        }
    }
}

pub(super) fn expr_uses_gc_directly(expr: &Expr) -> bool {
    if expr.ty.uses_gc_managed_refs() {
        return true;
    }
    match &expr.kind {
        ExprKind::Call(callee, args) => {
            builtin_call_uses_gc_directly(callee, args)
                || expr_uses_gc_directly(callee)
                || args.iter().any(expr_uses_gc_directly)
        }
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner) => expr_uses_gc_directly(inner),
        ExprKind::Field(base, _) => expr_uses_gc_directly(base),
        ExprKind::SliceIndex(base, index) => {
            expr_uses_gc_directly(base) || expr_uses_gc_directly(index)
        }
        ExprKind::SliceRange { base, start, end } => {
            expr_uses_gc_directly(base)
                || expr_uses_gc_directly(start)
                || end.as_ref().is_some_and(|end| expr_uses_gc_directly(end))
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            expr_uses_gc_directly(lhs) || expr_uses_gc_directly(rhs)
        }
        ExprKind::Catch { expr, block, .. } => {
            expr_uses_gc_directly(expr) || block_uses_gc_directly(block)
        }
        ExprKind::StructValueLiteral(fields) => fields
            .iter()
            .any(|field| expr_uses_gc_directly(&field.value)),
        ExprKind::ArrayValueLiteral(values) => values.iter().any(expr_uses_gc_directly),
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_uses_gc_directly(value)),
        ExprKind::ProtocolObject { object, .. } | ExprKind::ProtocolMethod { object, .. } => {
            expr_uses_gc_directly(object)
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => false,
    }
}

pub(super) fn expr_calls_gc_enabled(
    expr: &Expr,
    function_ids: &FunctionIds,
    gc_enabled: &[bool],
) -> bool {
    match &expr.kind {
        ExprKind::Call(callee, args) => {
            if let Some(function_id) = callee
                .resolved_to
                .as_deref()
                .and_then(|resolved| function_ids.get_resolved(resolved))
                && gc_enabled
                    .get(function_id.0 as usize)
                    .copied()
                    .unwrap_or(false)
            {
                return true;
            }
            expr_calls_gc_enabled(callee, function_ids, gc_enabled)
                || args
                    .iter()
                    .any(|arg| expr_calls_gc_enabled(arg, function_ids, gc_enabled))
        }
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner) => expr_calls_gc_enabled(inner, function_ids, gc_enabled),
        ExprKind::Field(base, _) => expr_calls_gc_enabled(base, function_ids, gc_enabled),
        ExprKind::SliceIndex(base, index) => {
            expr_calls_gc_enabled(base, function_ids, gc_enabled)
                || expr_calls_gc_enabled(index, function_ids, gc_enabled)
        }
        ExprKind::SliceRange { base, start, end } => {
            expr_calls_gc_enabled(base, function_ids, gc_enabled)
                || expr_calls_gc_enabled(start, function_ids, gc_enabled)
                || end
                    .as_ref()
                    .is_some_and(|end| expr_calls_gc_enabled(end, function_ids, gc_enabled))
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            expr_calls_gc_enabled(lhs, function_ids, gc_enabled)
                || expr_calls_gc_enabled(rhs, function_ids, gc_enabled)
        }
        ExprKind::Catch { expr, block, .. } => {
            expr_calls_gc_enabled(expr, function_ids, gc_enabled)
                || block_calls_gc_enabled(block, function_ids, gc_enabled)
        }
        ExprKind::StructValueLiteral(fields) => fields
            .iter()
            .any(|field| expr_calls_gc_enabled(&field.value, function_ids, gc_enabled)),
        ExprKind::ArrayValueLiteral(values) => values
            .iter()
            .any(|value| expr_calls_gc_enabled(value, function_ids, gc_enabled)),
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_calls_gc_enabled(value, function_ids, gc_enabled)),
        ExprKind::ProtocolObject { object, .. } | ExprKind::ProtocolMethod { object, .. } => {
            expr_calls_gc_enabled(object, function_ids, gc_enabled)
        }
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => false,
    }
}

pub(super) fn builtin_call_uses_gc_directly(callee: &Expr, args: &[Expr]) -> bool {
    let ExprKind::Builtin(kind) = &callee.kind else {
        return false;
    };
    match kind {
        ysa_syntax::BuiltinKind::WithGc
        | ysa_syntax::BuiltinKind::CreateGc
        | ysa_syntax::BuiltinKind::GcAllocator
        | ysa_syntax::BuiltinKind::GcCollect
        | ysa_syntax::BuiltinKind::GcSpawn
        | ysa_syntax::BuiltinKind::GcJoin => true,
        ysa_syntax::BuiltinKind::AllocatorCreate
        | ysa_syntax::BuiltinKind::AllocatorAlloc
        | ysa_syntax::BuiltinKind::AllocatorRealloc => args
            .first()
            .and_then(|allocator| allocator.const_value.as_ref())
            .is_some_and(|value| matches!(value, ysa_sema::Value::Allocator(AllocatorKind::Gc))),
        _ => false,
    }
}

pub(super) fn value_source_span(value: &Rvalue) -> Span {
    match value {
        Rvalue::Assert { source, .. }
        | Rvalue::Use { source, .. }
        | Rvalue::AtomicInit { source, .. }
        | Rvalue::AtomicLoad { source, .. }
        | Rvalue::VolatileLoad { source, .. }
        | Rvalue::VolatileStore { source, .. }
        | Rvalue::AtomicStore { source, .. }
        | Rvalue::AtomicRmw { source, .. }
        | Rvalue::AtomicCompareExchange { source, .. }
        | Rvalue::Binary { source, .. }
        | Rvalue::Compare { source, .. }
        | Rvalue::AggregateStruct { source, .. }
        | Rvalue::Variant { source, .. }
        | Rvalue::AddressOf { source, .. }
        | Rvalue::Cast { source, .. }
        | Rvalue::Not { source, .. }
        | Rvalue::GcEnable { source }
        | Rvalue::InitGc { source }
        | Rvalue::GcAllocator { source, .. }
        | Rvalue::GcSpawn { source, .. }
        | Rvalue::GcJoin { source, .. }
        | Rvalue::Alloc { source, .. }
        | Rvalue::Collect { source, .. }
        | Rvalue::Realloc { source, .. }
        | Rvalue::Free { source, .. }
        | Rvalue::SliceIndex { source, .. }
        | Rvalue::SliceRange { source, .. }
        | Rvalue::MemCopy { source, .. }
        | Rvalue::MemSet { source, .. }
        | Rvalue::Call { source, .. }
        | Rvalue::CallPtr { source, .. }
        | Rvalue::Closure { source, .. }
        | Rvalue::ProtocolObject { source, .. }
        | Rvalue::ProtocolCall { source, .. } => source.span,
    }
}

pub(super) fn builtin_element_type_at(
    args: &[Expr],
    index: usize,
    builtin_name: &str,
) -> Result<Type, String> {
    match args.get(index).and_then(|arg| arg.const_value.as_ref()) {
        Some(ysa_sema::Value::Type(ty)) => Ok(ty.clone()),
        _ => Err(format!(
            "builtin `@{builtin_name}` is missing its type argument"
        )),
    }
}

pub(super) fn expr_can_lower_to_operand(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_) => true,
        ExprKind::Deref(base) | ExprKind::Field(base, _) => expr_can_lower_to_operand(base),
        _ => false,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "semantic analysis has already verified that contextual f32 constants are representable"
)]
pub(super) fn lower_simple_operand_with_hint(
    expr: &Expr,
    expected_ty: Option<&Type>,
    struct_info: &StructLoweringTable,
    local_ids: &LocalIds,
) -> Result<Operand, String> {
    if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
        return Ok(Operand::Const(constant));
    }

    Ok(match &expr.kind {
        ExprKind::Int(value) => Operand::Const(Constant::Int(*value)),
        ExprKind::Float(bits) => match contextual_operand_type(expr, expected_ty) {
            Type::F32 => Operand::Const(Constant::F32((f64::from_bits(*bits) as f32).to_bits())),
            Type::F64 => Operand::Const(Constant::F64(*bits)),
            _ => {
                return Err(format!(
                    "float literal still has type `{}`; expected f32 or f64 context",
                    expr.ty.display()
                ));
            }
        },
        ExprKind::Bool(value) => Operand::Const(Constant::Bool(*value)),
        ExprKind::String(value) => Operand::Const(Constant::String(value.clone())),
        ExprKind::StructTypeLiteral(_) => {
            return Err("compile-time-only struct type literal reached MIR lowering".to_string());
        }
        ExprKind::StructValueLiteral(_) | ExprKind::ArrayValueLiteral(_) => {
            return Err("aggregate expression reached simple operand lowering".to_string());
        }
        ExprKind::ProtocolObject { .. } | ExprKind::ProtocolMethod { .. } => {
            return Err("dynamic protocol expression reached simple operand lowering".to_string());
        }
        ExprKind::TagValueLiteral { .. }
        | ExprKind::OptionNone
        | ExprKind::OptionSome(_)
        | ExprKind::ErrorUnionErr(_)
        | ExprKind::ErrorUnionOk(_) => {
            return Err("variant expression reached simple operand lowering".to_string());
        }
        ExprKind::Try(_) | ExprKind::OrElse(_, _) | ExprKind::Catch { .. } => {
            return Err("control-flow expression reached simple operand lowering".to_string());
        }
        ExprKind::Name(name) => Operand::Copy(Place {
            local: local_id_for_name(local_ids, name)?,
            projections: PlaceProjections::new(),
        }),
        ExprKind::InferredMember(name) => {
            return Err(format!(
                "compile-time-only inferred member `.{name}` reached MIR lowering"
            ));
        }
        ExprKind::Builtin(kind) => {
            return Err(format!(
                "compile-time-only builtin `@{}` reached MIR lowering",
                kind.name()
            ));
        }
        ExprKind::AddressOf(_) => {
            return Err("address-of expression reached simple operand lowering".to_string());
        }
        ExprKind::Not(_) => {
            return Err("not expression reached simple operand lowering".to_string());
        }
        ExprKind::SliceIndex(_, _) => {
            return Err("slice index reached simple operand lowering".to_string());
        }
        ExprKind::SliceRange { .. } => {
            return Err("slice range reached simple operand lowering".to_string());
        }
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            place.projections.push(Projection::Deref);
            Operand::Copy(place)
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            let index = field_projection_index(&base.ty, field, struct_info)?;
            place.projections.push(Projection::Field(index));
            Operand::Copy(place)
        }
        ExprKind::Call(_, _) => return Err("call reached simple operand lowering".to_string()),
        ExprKind::Binary(_, _, _) => {
            return Err("binary expression reached simple operand lowering".to_string());
        }
        ExprKind::Compare(_, _, _) => {
            return Err("comparison reached simple operand lowering".to_string());
        }
    })
}

pub(super) fn contextual_operand_type(expr: &Expr, expected_ty: Option<&Type>) -> Type {
    match (&expr.ty, expected_ty) {
        (Type::ConstFloat, Some(Type::F32)) => Type::F32,
        (Type::ConstFloat, Some(Type::F64)) => Type::F64,
        _ => expr.ty.clone(),
    }
}

pub(super) fn lower_compare_op(op: SemaCompareOp) -> CompareOp {
    match op {
        SemaCompareOp::Lt => CompareOp::Lt,
        SemaCompareOp::Le => CompareOp::Le,
        SemaCompareOp::Eq => CompareOp::Eq,
        SemaCompareOp::FloatLt => CompareOp::FloatLt,
        SemaCompareOp::FloatLe => CompareOp::FloatLe,
        SemaCompareOp::FloatEq => CompareOp::FloatEq,
    }
}

pub(super) fn compare_operand_type(lhs: &Expr, rhs: &Expr) -> Type {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        Type::ConstInt
    } else if lhs.ty == Type::ConstFloat && rhs.ty == Type::ConstFloat {
        Type::F64
    } else if lhs.ty == Type::ConstInt || lhs.ty == Type::ConstFloat {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    }
}

pub(super) fn constant_from_expr(expr: &Expr) -> Option<Constant> {
    constant_from_expr_with_hint(expr, None)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "semantic analysis has already verified that contextual f32 constants are representable"
)]
pub(super) fn constant_from_expr_with_hint(
    expr: &Expr,
    expected_ty: Option<&Type>,
) -> Option<Constant> {
    if matches!(
        expr.resolved_to.as_ref().map(|resolved| &resolved.kind),
        Some(ysa_sema::ResolvedKind::Local)
    ) {
        match expr.const_value {
            Some(ysa_sema::Value::Allocator(allocator))
                if !matches!(allocator, AllocatorKind::Gc) => {}
            _ => return None,
        }
    }

    if let Some(ysa_sema::Value::Float(bits)) = &expr.const_value {
        let ty = contextual_operand_type(expr, expected_ty);
        return match ty {
            Type::F32 => Some(Constant::F32((f64::from_bits(*bits) as f32).to_bits())),
            Type::F64 => Some(Constant::F64(*bits)),
            _ => None,
        };
    }

    expr.const_value.as_ref().and_then(constant_from_sema_value)
}

pub(super) fn constant_from_sema_value(value: &ysa_sema::Value) -> Option<Constant> {
    match value {
        ysa_sema::Value::Int(value) => Some(Constant::Int(*value)),
        ysa_sema::Value::Bool(value) => Some(Constant::Bool(*value)),
        ysa_sema::Value::String(value) => Some(Constant::String(value.clone())),
        ysa_sema::Value::Allocator(value) => Some(Constant::Allocator(*value)),
        ysa_sema::Value::Null(ty) => Some(Constant::Null(ty.clone())),
        ysa_sema::Value::ProcRef { .. }
        | ysa_sema::Value::Float(_)
        | ysa_sema::Value::Struct(_)
        | ysa_sema::Value::Array(_)
        | ysa_sema::Value::Variant { .. }
        | ysa_sema::Value::OptionNone
        | ysa_sema::Value::OptionSome(_)
        | ysa_sema::Value::Abi(_)
        | ysa_sema::Value::MemoryOrder(_)
        | ysa_sema::Value::Builtin(_)
        | ysa_sema::Value::Type(_)
        | ysa_sema::Value::ExternProc { .. }
        | ysa_sema::Value::ExternGcMode(_)
        | ysa_sema::Value::ExternCallbackBinding(_) => None,
    }
}

pub(super) fn lower_expr_place(
    expr: &Expr,
    struct_info: &StructLoweringTable,
    local_ids: &LocalIds,
) -> Result<Place, String> {
    Ok(match &expr.kind {
        ExprKind::Name(name) => Place {
            local: local_id_for_name(local_ids, name)?,
            projections: PlaceProjections::new(),
        },
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            place.projections.push(Projection::Deref);
            place
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids)?;
            let index = field_projection_index(&base.ty, field, struct_info)?;
            place.projections.push(Projection::Field(index));
            place
        }
        _ => {
            return Err(format!(
                "helper place lowering requires a place expression, found `{:?}` with type `{}`",
                expr.kind,
                expr.ty.display()
            ));
        }
    })
}

pub(super) fn current_field_type(
    ty: &Type,
    field: &str,
    struct_info: &StructLoweringTable,
) -> Result<Type, String> {
    match ty {
        Type::Aggregate(aggregate) => aggregate_info_by_type(aggregate, struct_info)
            .and_then(|info| {
                info.field_indices
                    .get(field)
                    .and_then(|index| info.field_types.get(*index as usize))
            })
            .cloned()
            .ok_or_else(|| format!("field `{field}` has no lowered type on `{}`", ty.display())),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => match field {
            "len" => Ok(Type::U64),
            "ptr" => Ok(Type::UnknownArray {
                element: Arc::clone(element),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            }),
            _ => Err(format!(
                "field `{field}` has no lowered type on `{}`",
                ty.display()
            )),
        },
        Type::String => match field {
            "len" => Ok(Type::U64),
            "ptr" => Ok(Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            }),
            _ => Err(format!(
                "field `{field}` has no lowered type on `{}`",
                ty.display()
            )),
        },
        _ => Err(format!(
            "field `{field}` has no lowered type on `{}`",
            ty.display()
        )),
    }
}

pub(super) fn aggregate_info_by_type<'a>(
    aggregate: &AggregateType,
    struct_info: &'a StructLoweringTable,
) -> Option<&'a StructLoweringInfo> {
    struct_info.get(aggregate)
}

pub(super) fn field_projection_index(
    ty: &Type,
    field: &str,
    struct_info: &StructLoweringTable,
) -> Result<u32, String> {
    match ty {
        Type::Aggregate(aggregate) => aggregate_info_by_type(aggregate, struct_info)
            .and_then(|info| info.field_indices.get(field))
            .copied()
            .ok_or_else(|| {
                format!(
                    "field `{field}` has no lowered projection index on `{}`",
                    ty.display()
                )
            }),
        Type::Slice { .. } | Type::String => match field {
            "len" => Ok(0),
            "ptr" => Ok(1),
            _ => Err(format!(
                "field `{field}` has no lowered projection index on `{}`",
                ty.display()
            )),
        },
        _ => Err(format!(
            "field `{field}` has no lowered projection index on `{}`",
            ty.display()
        )),
    }
}

pub(super) fn proc_is_runtime_lowerable(proc: &ysa_sema::ProcDecl) -> bool {
    !proc.comptime
        && proc
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && is_mir_lowerable_type(&proc.return_type)
}

pub(super) fn is_compile_time_only_type(ty: &Type) -> bool {
    matches!(ty, Type::Type | Type::Module(_))
}

pub(super) fn is_mir_lowerable_type(ty: &Type) -> bool {
    match ty {
        Type::Unknown => false,
        Type::Slice { element, .. } | Type::Option(element) => is_mir_lowerable_type(element),
        Type::ErrorUnion { error, payload } => {
            is_mir_lowerable_type(error) && is_mir_lowerable_type(payload)
        }
        Type::Pointer { pointee, .. } => is_mir_lowerable_type(pointee),
        other => !is_compile_time_only_type(other),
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

pub(super) fn build_struct_shapes(struct_info: StructLoweringTable) -> MirStructTable {
    struct_info
        .into_entries()
        .into_iter()
        .map(|(decl_id, info)| {
            let (field_names, field_types, kind) = match info.kind {
                AggregateKind::Struct => {
                    (info.field_names, info.field_types, MirAggregateKind::Struct)
                }
                AggregateKind::Tag => {
                    let mut field_names = vec!["$tag".to_string()];
                    let variant_count = info.field_names.len();
                    field_names.extend(info.field_names);
                    let mut field_types = Vec::with_capacity(info.field_types.len() + 1);
                    field_types.push(tag_discriminant_type(variant_count));
                    field_types.extend(info.field_types);
                    (field_names, field_types, MirAggregateKind::Tag)
                }
                AggregateKind::Flags(repr) => (
                    vec!["$bits".to_string()],
                    vec![repr.storage_type()],
                    MirAggregateKind::Flags,
                ),
                AggregateKind::Union => (
                    info.field_names.clone(),
                    info.field_types.clone(),
                    MirAggregateKind::Union,
                ),
                AggregateKind::Opaque => (Vec::new(), Vec::new(), MirAggregateKind::Opaque),
            };
            (
                decl_id,
                MirStruct {
                    name: info.name,
                    kind,
                    field_names,
                    field_types,
                },
            )
        })
        .collect()
}

pub(super) fn tag_discriminant_type(variant_count: usize) -> Type {
    if u8::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U8
    } else if u16::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U16
    } else if u32::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U32
    } else {
        Type::U64
    }
}

pub(super) fn struct_field_order<'a>(
    struct_info: &'a StructLoweringTable,
    aggregate: &AggregateType,
) -> Result<&'a [String], String> {
    let Some(fields) = aggregate_info_by_type(aggregate, struct_info) else {
        return Err(format!(
            "aggregate `{}` has no lowered struct shape",
            aggregate.name
        ));
    };
    Ok(&fields.field_names)
}

pub(super) fn tag_variant_index_from_type(
    ty: &Type,
    variant_name: &str,
    struct_info: &StructLoweringTable,
) -> Result<u32, String> {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => Ok(0),
            "ok" => Ok(1),
            _ => Err(format!(
                "variant `{variant_name}` is not defined on `{}`",
                ty.display()
            )),
        };
    }
    let Type::Aggregate(aggregate) = ty else {
        return Err(format!(
            "variant `{variant_name}` lookup requires a tag, found `{}`",
            ty.display()
        ));
    };
    aggregate_info_by_type(aggregate, struct_info)
        .and_then(|info| info.field_indices.get(variant_name))
        .copied()
        .ok_or_else(|| {
            format!(
                "variant `{variant_name}` is not defined on `{}`",
                ty.display()
            )
        })
}

pub(super) fn tag_variant_payload_index(
    ty: &Type,
    variant_name: &str,
    struct_info: &StructLoweringTable,
) -> Result<u32, String> {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => Ok(1),
            "ok" => Ok(2),
            _ => Err(format!(
                "variant `{variant_name}` is not defined on `{}`",
                ty.display()
            )),
        };
    }
    tag_variant_index_from_type(ty, variant_name, struct_info)?
        .checked_add(1)
        .ok_or_else(|| format!("variant payload index overflow for `{}`", ty.display()))
}

#[cfg(test)]
mod tests {
    use std::{fmt::Write as _, sync::Arc};

    use ysa_diagnostics::Span;
    use ysa_sema::{Decl, ExprKind, ModuleKey, Stmt, Type, analyze, analyze_with_module_key};
    use ysa_syntax::parse;

    use crate::{
        CallTarget, CompareOp, Constant, FunctionId, Operand, Place, Projection, Rvalue, Statement,
        Terminator, lower_to_mir,
    };

    #[test]
    fn lowers_noreturn_asm_to_an_unreachable_terminator() {
        let source = r#"
            main :: proc() i64 {
                @asm(
                    ["ud2"],
                    [
                    ],
                    [],
                    [.noreturn],
                )
            }
        "#;
        let analysis = analyze(&parse(source).module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[0].blocks[0];
        match &block.terminator {
            Terminator::Unreachable { .. } => {}
            other => panic!("noreturn asm must terminate its block, got {other:?}"),
        }
        match &block.statements[..] {
            [crate::Statement::Asm { noreturn: true, .. }] => {}
            other => panic!("expected a single asm statement, got {other:?}"),
        }
    }

    trait Required<T> {
        fn required(self) -> T;
    }

    impl<T, E: std::fmt::Debug> Required<T> for Result<T, E> {
        fn required(self) -> T {
            match self {
                Ok(value) => value,
                Err(error) => panic!("test operation failed: {error:?}"),
            }
        }
    }

    trait RequiredError<E> {
        fn required_error(self) -> E;
    }

    impl<T, E> RequiredError<E> for Result<T, E> {
        fn required_error(self) -> E {
            let Err(error) = self else {
                panic!("test expected an error");
            };
            error
        }
    }

    #[test]
    fn lower_to_mir_reports_missing_return_with_source_location() {
        let source = "main :: proc() i32 {}";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let error = lower_to_mir(&analysis.module).required_error();

        assert_eq!(error.source_path.as_deref(), Some("<memory>"));
        assert_eq!(error.span, Some(Span::new(0, 4)));
        assert!(
            error
                .function
                .as_deref()
                .is_some_and(|name| name.ends_with("main"))
        );
        assert!(error.message.contains("without returning a value"));
    }

    #[test]
    fn lower_to_mir_reports_malformed_option_expression_without_panicking() {
        let parsed = parse("main :: proc() i32 { return 1 }");
        let mut module = analyze(&parsed.module).module;
        let Some(return_expr) = module.decls.iter_mut().find_map(|decl| {
            let Decl::Proc(proc) = decl else {
                return None;
            };
            Arc::make_mut(proc)
                .body
                .statements
                .iter_mut()
                .find_map(|statement| {
                    let Stmt::Return {
                        value: Some(value), ..
                    } = statement
                    else {
                        return None;
                    };
                    Some(value)
                })
        }) else {
            panic!("test semantic module must contain a return expression");
        };
        let inner = return_expr.clone();
        return_expr.kind = ExprKind::OptionSome(Box::new(inner));
        return_expr.const_value = None;
        let span = return_expr.span;

        let error = lower_to_mir(&module).required_error();
        assert_eq!(error.source_path.as_deref(), Some("<memory>"));
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("non-option type `i32`"));
    }

    #[test]
    fn lower_to_mir_reports_unregistered_local_without_panicking() {
        let parsed = parse("main :: proc() i32 { return 1 }");
        let mut module = analyze(&parsed.module).module;
        let Some(return_expr) = module.decls.iter_mut().find_map(|decl| {
            let Decl::Proc(proc) = decl else {
                return None;
            };
            Arc::make_mut(proc)
                .body
                .statements
                .iter_mut()
                .find_map(|statement| {
                    let Stmt::Return {
                        value: Some(value), ..
                    } = statement
                    else {
                        return None;
                    };
                    Some(value)
                })
        }) else {
            panic!("test semantic module must contain a return expression");
        };
        return_expr.kind = ExprKind::Name("missing".to_string());
        return_expr.const_value = None;
        return_expr.resolved_to = None;
        let span = return_expr.span;

        let error = lower_to_mir(&module).required_error();
        assert_eq!(error.source_path.as_deref(), Some("<memory>"));
        assert_eq!(error.span, Some(span));
        assert!(error.message.contains("local `missing` was not registered"));
    }

    #[test]
    fn lower_to_mir_preserves_source_path_and_binary_span() {
        let source = "main :: proc() i32 {\n    value := 1 + 2\n    return value\n}\n";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();

        assert_eq!(mir.source_path.as_deref(), Some("<memory>"));
        let statement = &mir.functions[0].blocks[0].statements[0];
        let Statement::Assign { value, .. } = statement else {
            panic!("expected assign");
        };
        let Rvalue::Binary { source, .. } = value else {
            panic!("expected binary");
        };
        assert_ne!(source.span, Span::new(0, 0));

        let Some(statement) = analysis.module.decls.iter().find_map(|decl| {
            if let ysa_sema::Decl::Proc(proc) = decl {
                proc.body.statements.first()
            } else {
                None
            }
        }) else {
            panic!("expected procedure statement");
        };
        let Stmt::Bind { value: expr, .. } = statement else {
            panic!("expected bind");
        };
        assert_eq!(source.span, expr.span);
    }

    #[test]
    fn lowers_struct_field_accesses_to_projected_places() {
        let source = r"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc(input: mut Vec2) i64 {
                point : Vec2 = input
                value :: point.x
                point.x = value
                return value
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[1] else {
            panic!("expected value binding assignment");
        };
        let Rvalue::Use {
            operand: Operand::Copy(place),
            ..
        } = value
        else {
            panic!("expected projected copy operand");
        };
        assert_eq!(place.projections.as_slice(), &[Projection::Field(0)]);

        let Statement::Assign { target, .. } = &block.statements[2] else {
            panic!("expected field assignment");
        };
        assert_eq!(target.projections.as_slice(), &[Projection::Field(0)]);
    }

    #[test]
    fn lowers_typed_struct_value_literals_to_aggregate_rvalues() {
        let source = r"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : Vec2 : Vec2.{
                    y: 2,
                    x: 1,
                }
                return point.y
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected point binding assignment");
        };
        let Rvalue::AggregateStruct { fields, .. } = value else {
            panic!("expected aggregate struct rvalue");
        };
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0], Operand::Const(super::Constant::Int(1)));
        assert_eq!(fields[1], Operand::Const(super::Constant::Int(2)));
    }

    #[test]
    fn lowers_match_statements_to_switch_terminators() {
        let source = r"
            main :: proc(value: bool) i32 {
                match value {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();

        let Some(Terminator::Switch {
            discr,
            arms,
            otherwise,
            ..
        }) = mir.functions[0]
            .blocks
            .iter()
            .find_map(|block| match &block.terminator {
                switch @ Terminator::Switch { arms, .. }
                    if arms
                        .iter()
                        .any(|(constant, _)| *constant == Constant::Bool(true)) =>
                {
                    Some(switch)
                }
                _ => None,
            })
        else {
            panic!("expected ordered boolean pattern decision");
        };
        assert!(matches!(discr, Operand::Copy(_)));
        assert_eq!(arms.len(), 1);
        assert_eq!(arms[0].0, super::Constant::Bool(true));
        assert!(otherwise.is_some());
    }

    #[test]
    fn does_not_emit_join_block_when_all_match_arms_return() {
        let source = r#"
            main :: proc() i32 {
                value :: "yes"
                match value {
                    "yes" => {
                        return 7
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();

        assert!(
            mir.functions[0]
                .blocks
                .iter()
                .all(|block| !matches!(block.terminator, Terminator::Return { value: None, .. }))
        );
    }

    #[test]
    fn lowers_direct_proc_calls() {
        let source = r"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                result : i32 : add_one(4)
                return result
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[1].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected call assignment");
        };
        let Rvalue::Call {
            callee,
            abi,
            safepoint,
            args,
            ..
        } = value
        else {
            panic!("expected call rvalue");
        };
        assert_eq!(*callee, CallTarget::Function(FunctionId(0)));
        assert_eq!(*abi, crate::CallAbi::Ysa);
        assert!(!safepoint);
        assert_eq!(args.as_slice(), &[Operand::Const(super::Constant::Int(4))]);
    }

    #[test]
    fn lowers_extern_proc_calls_to_symbol_name() {
        let source = r#"
            abs :: @extern(.c, "abs", proc(value: i32) i32)

            main :: proc() i32 {
                result : i32 : abs(-7)
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected call assignment");
        };
        let Rvalue::Call {
            callee,
            abi,
            safepoint,
            args,
            ..
        } = value
        else {
            panic!("expected call rvalue");
        };
        assert_eq!(*callee, CallTarget::Extern("abs".to_string()));
        assert_eq!(*abi, crate::CallAbi::NativeC);
        assert!(!safepoint);
        assert_eq!(args.as_slice(), &[Operand::Const(super::Constant::Int(-7))]);
    }

    #[test]
    fn marks_calls_to_gc_enabled_callees_as_safepoints() {
        let source = r"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                @withGC()
                result : i32 : bump()
                return result
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(safepoint);
    }

    #[test]
    fn marks_gc_enabled_callees_as_safepoints_without_local_with_gc() {
        let source = r"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                result : i32 : bump()
                return result
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(safepoint);
    }

    #[test]
    fn infers_gc_enabled_callees_from_gc_alloc_without_with_gc() {
        let source = r"
            make_value :: proc() ^mut i32 {
                value := @createGC().allocator().create(i32)
                return value
            }

            main :: proc() ^mut i32 {
                return make_value()
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();

        assert!(mir.functions[0].gc_enabled);
        let block = &mir.functions[1].blocks[0];
        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(safepoint);
    }

    #[test]
    fn named_gc_allocator_keeps_its_runtime_state_operand() {
        let source = r"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                value :: alloc.create(i32)
                value^ = 1
                return value^
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Alloc {
                            allocator_value: Operand::Copy(_),
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_for_range_to_counted_cfg() {
        let source = r"
            main :: proc() i64 {
                sum : i64 = 0
                for 0..<5 |index| {
                    sum = sum + index
                }
                return sum
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert_eq!(function.blocks.len(), 5);
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare {
                            op: CompareOp::Lt,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_integer_match_ranges_to_ordered_comparisons() {
        let source = r"
            main :: proc(value: i32) i32 {
                match value {
                    1..<4 => { return 1 }
                    4..=8 => { return 2 }
                    _ => { return 0 }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];
        let comparisons = function
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare { .. },
                        ..
                    }
                )
            })
            .count();
        assert_eq!(comparisons, 4);
    }

    #[test]
    fn lowers_for_slice_to_index_and_element_access() {
        let source = r"
            main :: proc(args: []string) u64 {
                count : u64 = 0
                for args |index, item| {
                    count = index + 1
                }
                return count
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert_eq!(function.blocks.len(), 5);
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::SliceIndex { .. },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_inclusive_for_range_without_unconditional_terminal_increment() {
        let source = r"
            main :: proc() u8 {
                start : u8 = 255
                seen : bool = false
                for start..=start |value| {
                    seen = true
                }
                match seen {
                    true => {
                        return 0
                    }
                    _ => {
                        return 1
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    otherwise: Some(_),
                    ..
                }
            ) && block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare {
                            op: CompareOp::Lt,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_while_to_loop_cfg() {
        let source = r"
            main :: proc() i32 {
                count : i32 = 0
                keep_going : bool = true
                while keep_going {
                    count = count + 1
                    keep_going = false
                }
                return count
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!(function.blocks.len() >= 4);
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.len() == 1 && arms[0].0 == Constant::Bool(true)
            )
        }));
    }

    #[test]
    fn lowers_option_match_to_tag_switch_and_payload_binding() {
        let source = r"
            Node :: struct {
                value : i32,
                next : ?^Node,
            }

            main :: proc() i32 {
                tail : Node = Node.{
                    value: 32,
                    next: None,
                }
                head : Node = Node.{
                    value: 10,
                    next: Some(^tail),
                }
                match head.next {
                    Some(node) => {
                        return node^.value
                    }
                    None => {
                        return 0
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!([true, false].into_iter().all(|expected| {
            function.blocks.iter().any(|block| {
                matches!(
                    block.terminator,
                    Terminator::Switch {
                        ref arms,
                        otherwise: Some(_),
                        ..
                    } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(expected))
                )
            })
        }));
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Use {
                            operand: Operand::Copy(Place {
                                projections,
                                ..
                            }),
                            ..
                        },
                        ..
                    } if projections.last() == Some(&Projection::Field(1))
                )
            })
        }));
    }

    #[test]
    fn lowers_tag_constructor_and_match() {
        let source = r"
            MyTag :: tag {
                num : i32,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!(matches!(
            function.blocks[0].statements[0],
            Statement::Assign {
                value: Rvalue::Variant {
                    variant_index: 0,
                    ..
                },
                ..
            }
        ));
        assert!(
            [0, 1]
                .into_iter()
                .all(|expected| function.blocks.iter().any(|block| {
                    matches!(
                        block.terminator,
                        Terminator::Switch {
                            ref arms,
                            otherwise: Some(_),
                            ..
                        } if arms.iter().any(|(constant, _)| *constant == Constant::Int(expected))
                    )
                }))
        );
    }

    #[test]
    fn lowers_tag_constructor_with_struct_payload() {
        let source = r"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            MyTag :: tag {
                pair : Pair,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.pair{Pair.{
                    left: 10,
                    right: 32,
                }}
                match value {
                    .pair |item| => {
                        return item.right
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Variant {
                            variant_index: 0,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_empty_tag_variant() {
        let source = r"
            MyTag :: tag {
                empty : void,
                int : i32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.empty{}
                match value {
                    .empty => {
                        return 0
                    }
                    .int |item| => {
                        return item
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Variant {
                            variant_index: 0,
                            payload: None,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_error_union_match_binding() {
        let source = r"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            main :: proc() i32 {
                result : MyError!i32 = parse(false)
                match result {
                    .err |err| => {
                        match err {
                            .not_found => {
                                return 42
                            }
                        }
                    }
                    .ok |value| => {
                        return value
                    }
                }
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[1];

        assert!(function.locals.iter().any(|local| local.name == "err"));
        assert!([false, true].into_iter().all(|expected| {
            function.blocks.iter().any(|block| {
                matches!(
                    block.terminator,
                    Terminator::Switch {
                        ref arms,
                        otherwise: Some(_),
                        ..
                    } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(expected))
                )
            })
        }));
    }

    #[test]
    fn widens_large_tag_discriminants() {
        let mut source = String::from("Big :: tag {\n");
        for index in 0..260 {
            assert!(
                writeln!(source, "    v{index} : void,").is_ok(),
                "writing to a String unexpectedly failed"
            );
        }
        source.push_str("}\n");

        let parsed = parse(&source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module).required();
        let Some(big) = mir.structs.values().find(|shape| shape.name == "Big") else {
            panic!("expected Big MIR shape");
        };
        assert_eq!(big.field_types[0], Type::U16);
    }

    #[test]
    fn lowers_generated_struct_methods_with_anonymous_struct_members() {
        let source = r"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size : u64,
                    items : [](.c_alloc)mut T,
                    set_first :: proc(self: ^mut ArrayList(T), value: T) void {
                        self^.items[0] = value
                    }
                    first :: proc(self: ArrayList(T)) T {
                        return self.items[0]
                    }
                }
            }

            main :: proc(list: ArrayList(i32)) i32 {
                return list.first()
            }
        ";
        let parsed = parse(source);
        let analysis = analyze_with_module_key(
            &parsed.module,
            ModuleKey::SourcePath("src/main.ysa".to_string().into()),
        );
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let _mir = lower_to_mir(&analysis.module).required();
    }

    #[test]
    fn lowers_slice_index_expressions_to_slice_index_rvalues() {
        let source = r"
            main :: proc(items: []i32) i32 {
                value :: items[0]
                return value
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::SliceIndex { .. },
                    ..
                }
            )
        }));
    }

    #[test]
    fn lowers_slice_index_assignment_targets_to_index_projections() {
        let source = r"
            main :: proc(items: []mut i32) void {
                items[0] = 7
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    target: Place { projections, .. },
                    ..
                } if matches!(projections.as_slice(), [Projection::Index(_)])
            )
        }));
    }

    #[test]
    fn lowers_address_of_slice_index_places_to_index_projections() {
        let source = r"
            main :: proc(items: []mut i32) ^mut i32 {
                return ^items[0]
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::AddressOf {
                        place: Place { projections, .. },
                        ..
                    },
                    ..
                } if matches!(projections.as_slice(), [Projection::Index(_)])
            )
        }));
    }

    #[test]
    fn lowers_logical_not_rvalues() {
        let source = r"
            main :: proc() bool {
                value :: not false
                return value
            }
        ";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module).required();
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Not { .. },
                    ..
                }
            )
        }));
    }
}
