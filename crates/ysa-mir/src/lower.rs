use crate::{
    BasicBlock, BasicBlockId, CompareOp, Constant, FunctionId, Local, LocalId, MirAggregateKind,
    MirAsmDirection, MirAsmOperand, MirFunction, MirModule, MirStruct, MirStructTable, Operand,
    Place, PlaceIndex, PlaceProjections, Projection, Rvalue, SourceInfo, Statement, Terminator,
};
use std::collections::HashMap;
use std::sync::Arc;

use ysa_diagnostics::Span;
use ysa_sema::{
    AggregateKey, AggregateKind, AggregateType, Block, CompareOp as SemaCompareOp, Expr, ExprKind,
    ForSource, MatchPattern, ParamMode, SemanticModule, Stmt, Type,
};

mod assertion;
mod calls;
mod cfg;
mod constants;
mod control;
mod error;
mod finish;
mod flow;
mod gc;
mod gc_threads;
mod helpers;
mod inputs;
mod operands;
mod patterns;
mod payloads;
mod places;
mod shapes;
mod state;
mod statements;
#[cfg(test)]
mod tests;
mod values;

use constants::{
    compare_operand_type, constant_from_expr, constant_from_expr_with_hint,
    contextual_operand_type, expr_can_lower_to_operand, lower_compare_op,
    lower_simple_operand_with_hint,
};
pub use error::MirLowerError;
use error::{lower_error, try_index_u32};
use finish::finish_lowered_function;
use gc::collect_gc_enabled_procs;
use helpers::{local_id_for_name, value_source_span};
use inputs::{
    collect_function_ids, collect_mir_lowering_inputs, collect_runtime_proc_param_types,
    for_stmt_is_mir_lowerable, is_mir_lowerable_type,
};
use shapes::{
    aggregate_info_by_type, build_struct_shapes, current_field_type, field_projection_index,
    struct_field_order, tag_variant_index_from_type, tag_variant_payload_index,
};
use state::{
    BasicBlockDraft, CatchOperandLowering, ForRangeLowering, FunctionIds, FunctionLowerer,
    GiveTarget, LocalIds, LoopTarget, PayloadSwitchLowering, RuntimeProc, StructLoweringInfo,
    StructLoweringTable, place_clone_with_projection, place_with_projection,
    proc_ref_constant_from_expr,
};

fn source_info_or_default(span: Option<Span>) -> SourceInfo {
    span.map_or(
        SourceInfo {
            span: Span::new(0, 0),
        },
        |span| SourceInfo { span },
    )
}

fn match_pattern_source_span(pattern: &MatchPattern) -> Span {
    match pattern {
        MatchPattern::Wildcard(span)
        | MatchPattern::Int(_, span)
        | MatchPattern::Bool(_, span)
        | MatchPattern::String(_, span)
        | MatchPattern::OptionNone(span)
        | MatchPattern::OptionSome { span, .. }
        | MatchPattern::TagVariant { span, .. }
        | MatchPattern::Struct { span, .. }
        | MatchPattern::IntRange { span, .. } => *span,
        MatchPattern::Binding(binding) => binding.definition_span,
    }
}

#[derive(Clone, Copy)]
struct PatternTargets {
    matched: BasicBlockId,
    otherwise: Option<BasicBlockId>,
}

#[derive(Clone, Copy)]
struct PatternTestContext<'a> {
    place: &'a Place,
    ty: &'a Type,
    targets: PatternTargets,
    local_ids: &'a LocalIds,
}

fn proc_ref_rvalue(
    expr: &Expr,
    expected_ty: Option<&Type>,
    function_ids: &FunctionIds,
) -> Option<Rvalue> {
    proc_ref_constant_from_expr(expr, function_ids).map(|constant| Rvalue::Use {
        source: SourceInfo { span: expr.span },
        ty: contextual_operand_type(expr, expected_ty),
        operand: Operand::Const(constant),
    })
}

/// Performs the MIR `lower_to_mir` operation.
///
/// # Errors
///
/// Returns a structured, source-associated error when semantic input cannot be represented in MIR.
pub fn lower_to_mir(module: &SemanticModule) -> Result<MirModule, MirLowerError> {
    lower_to_mir_with_imports(module, std::iter::empty())
}

/// Performs the MIR `lower_to_mir_with_imports` operation.
///
/// # Errors
///
/// Returns a structured, source-associated error when any reachable procedure cannot be lowered.
pub fn lower_to_mir_with_imports<'a>(
    module: &'a SemanticModule,
    imported_modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> Result<MirModule, MirLowerError> {
    let source_path = match &module.module_key {
        ysa_sema::ModuleKey::SourcePath(path) => Some(path.to_string()),
        _ => None,
    };
    let imported_module_list: Vec<&SemanticModule> = imported_modules.into_iter().collect();
    let (struct_info, procs) = collect_mir_lowering_inputs(
        std::iter::once(module).chain(imported_module_list.iter().copied()),
        module.module_id,
    )?;
    let function_ids = collect_function_ids(&procs, source_path.as_deref())?;
    let gc_enabled_procs = collect_gc_enabled_procs(&procs, &function_ids);
    let runtime_proc_param_types = collect_runtime_proc_param_types(&procs);
    let functions = procs
        .iter()
        .map(|proc| {
            lower_function_to_mir(
                *proc,
                source_path.as_deref(),
                &struct_info,
                &gc_enabled_procs,
                &runtime_proc_param_types,
                &function_ids,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(MirModule {
        source_path,
        line_starts: vec![0],
        structs: build_struct_shapes(struct_info),
        functions,
        // Each source module is emitted as its own object. Copying imported
        // assembly here would define the same symbols in every object.
        global_asm: module
            .global_asm
            .iter()
            .map(|line| crate::MirGlobalAsm {
                text: line.text.clone(),
                contract: line.contract,
            })
            .collect(),
    })
}

fn lower_function_to_mir(
    runtime_proc: RuntimeProc<'_>,
    source_path: Option<&str>,
    struct_info: &StructLoweringTable,
    gc_enabled_procs: &[bool],
    runtime_proc_param_types: &[Vec<&Type>],
    function_ids: &FunctionIds,
) -> Result<MirFunction, MirLowerError> {
    let RuntimeProc {
        module_id,
        proc,
        export: _,
    } = runtime_proc;
    let mut local_ids = LocalIds::new();
    let function = proc.canonical_path.mangle();
    let function_span = Some(proc.source_name.span);
    let function_id = function_ids
        .get_proc(
            module_id,
            proc.decl_id,
            proc.canonical_path.instantiation.as_ref(),
        )
        .ok_or_else(|| {
            lower_error(
                source_path,
                function_span,
                Some(function.as_str()),
                "procedure has no registered MIR function identifier",
            )
        })?;
    let gc_enabled = gc_enabled_procs
        .get(function_id.0 as usize)
        .copied()
        .ok_or_else(|| {
            lower_error(
                source_path,
                function_span,
                Some(function.as_str()),
                "procedure GC classification is missing for its function identity",
            )
        })?;
    let mut lowerer = FunctionLowerer {
        source_path,
        function: &function,
        struct_info,
        gc_enabled_procs,
        runtime_proc_param_types,
        function_ids,
        return_type: proc.return_type.clone(),
        locals: proc
            .params
            .iter()
            .filter(|param| param.mode == ParamMode::Runtime)
            .enumerate()
            .map(|(index, param)| {
                let id = LocalId(try_index_u32(
                    index,
                    "MIR local arena",
                    source_path,
                    Some(param.binding.definition_span),
                    Some(function.as_str()),
                )?);
                local_ids.insert(param.binding.name.clone(), id);
                Ok(Local {
                    name: param.binding.name.clone(),
                    definition_span: Some(param.binding.definition_span),
                    ty: param.binding.ty.clone(),
                    mutable: param.binding.mutable,
                })
            })
            .collect::<Result<Vec<_>, MirLowerError>>()?,
        blocks: vec![BasicBlockDraft {
            statements: Vec::new(),
            terminator: None,
        }],
        defer_scopes: Vec::new(),
        loop_targets: Vec::new(),
        assertion_captures: None,
    };
    let end_block = lowerer.lower_block(&proc.body, BasicBlockId(0), &mut local_ids)?;
    finish_lowered_function(
        runtime_proc,
        source_path,
        &function,
        function_span,
        gc_enabled,
        lowerer,
        end_block,
    )
}
