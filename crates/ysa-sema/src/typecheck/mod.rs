use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, Span, TypeMismatchGuidance};
use ysa_syntax as syntax;

use crate::{
    AbiKind, AggregateKind, AggregateType, AllocatorKind, BinaryOp, Binding, Block, CanonicalPath,
    CompareOp, ConstDecl, ConstHead, ContainerId, Decl, DeclHead, DeclId, DeclInfo, DeclTable,
    ElaboratedModule, Expr, ExprFact, ExprId, ExprKind, FieldDecl, FieldValueExpr, ForSource,
    ForStmt, MatchArm, MatchPattern, MemoryOrder, ModuleId, ModuleKey, ModuleRegistry, Name,
    ParamMode, Place, PlaceProjection, PlaceProjections, ProcBodyResult, ProcDecl, ProcHead,
    ProcParam, ProcTypeParam, ProtocolConstraint, ProtocolDecl, ResolvedKind, ResolvedName,
    SemanticModule, SpecializationUse, Stmt, StructTable, Symbol, SymbolInterner, Type,
    TypeReference, TypedModule, Value, WhileStmt, builtin_module_registry,
    builtins::resolve_import_target,
    collect_decl_table,
    comptime::format_comptime_arg_syntax,
    decls::resolve_type_in_heads,
    display_path_segments,
    elaboration::elaborated_containers,
    layout::{
        collect_struct_table_from_heads_with_imports, elaborated_heads,
        validate_struct_layouts_from_heads_with_imports,
    },
    substitute_type_args,
    typecheck::normalize::{normalize_proc_body_types, normalize_proc_body_types_with_context},
    typecheck::syntax_maps::{
        GeneratedSyntaxMaps, SourceSyntaxMaps, collect_source_syntax_maps,
        generated_analysis_context, generated_syntax_maps, provenance_analysis_context,
    },
};

mod analysis;
mod block;
mod builtins;
mod calls;
mod declaration_checks;
mod expr;
mod expr_access;
mod expr_aggregates;
mod expr_calls;
mod expr_control;
mod expr_literals;
mod ffi_boundaries;
mod gc_threads;
mod headers;
mod module;
mod normalize;
mod patterns;
mod place;
mod resolution;
mod scope;
mod syntax_maps;
mod type_lowering;
mod type_paths;
mod type_refs;
mod types;

pub use syntax_maps::ProcBodyAnalysisContext;

use crate::type_contains_allocator as module_type_contains_allocator;

#[derive(Clone, Debug)]
struct BindingInfo {
    name: Name,
    ty: Type,
    reassignable: bool,
    mutable: bool,
    const_value: Option<Value>,
}

struct ScopeStack {
    interner: SymbolInterner,
    scopes: Vec<HashMap<Symbol, BindingInfo>>,
}

#[derive(Default)]
struct Analyzer {
    comptime: bool,
    next_expr_id: u32,
    expr_facts: Vec<ExprFact>,
    specialization_uses: Vec<SpecializationUse>,
    diagnostics: Vec<Diagnostic>,
    loop_labels: Vec<Option<(String, Span)>>,
}

#[derive(Clone, Copy)]
struct BodyAnalysisCtx<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    heads: &'a [DeclHead],
    local_module: &'a ModuleKey,
    local_module_id: ModuleId,
    module_registry: &'a ModuleRegistry,
    return_type: &'a Type,
    give_type: Option<&'a Type>,
    loop_depth: usize,
    lexical_container_id: ContainerId,
    current_container_id: ContainerId,
    current_proc: Option<&'a ProcHead>,
    runtime_lowerable: bool,
    in_defer: bool,
}

#[derive(Clone, Copy)]
struct ExprAnalysisCtx<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    heads: &'a [DeclHead],
    local_module: &'a ModuleKey,
    local_module_id: ModuleId,
    module_registry: &'a ModuleRegistry,
    lexical_container_id: ContainerId,
    current_container_id: ContainerId,
    current_proc: Option<&'a ProcHead>,
    return_type: &'a Type,
    runtime_lowerable: bool,
    in_defer: bool,
}

impl<'a> BodyAnalysisCtx<'a> {
    fn expr(self) -> ExprAnalysisCtx<'a> {
        ExprAnalysisCtx {
            struct_table: self.struct_table,
            decl_table: self.decl_table,
            heads: self.heads,
            local_module: self.local_module,
            local_module_id: self.local_module_id,
            module_registry: self.module_registry,
            lexical_container_id: self.lexical_container_id,
            current_container_id: self.current_container_id,
            current_proc: self.current_proc,
            return_type: self.return_type,
            runtime_lowerable: self.runtime_lowerable,
            in_defer: self.in_defer,
        }
    }
}

struct ConstAnalysisResult {
    decl: ConstDecl,
    diagnostics: Vec<Diagnostic>,
}

pub(crate) use self::patterns::analyze_match_pattern;
pub use self::types::format_type_syntax;
use self::{
    builtins::{
        abi_kind_for_member, allocator_kind_for_member, builtin_method_name_for_receiver,
        evaluate_builtin_call, extern_proc_type, integer_argument_valid, proc_value_type,
    },
    patterns::{PatternCoverage, lookup_field_decl, lookup_field_type},
    resolution::{
        can_resolve_container_member, current_module_key, find_called_proc_head,
        find_method_for_type, find_method_proc_head, find_protocol_by_identity,
        protocol_method_signature_matches, resolve_container_member, resolve_current_module_member,
        resolve_direct_call, substitute_protocol_self,
    },
    scope::{expr_is_place, expr_place_is_mutable},
    types::{
        LoweredBinarySyntax, analyze_binary_expr, analyze_compare_expr, block_guarantees_exit,
        block_guarantees_give_or_return, current_proc_error_type, integer_bit_width,
        is_compile_time_only_type, lower_binary_syntax, proc_is_runtime_lowerable,
        resolve_for_range_type, statement_guarantees_exit, type_mismatch_guidance,
        types_compatible_with_value, wrap_expr_for_expected_type,
    },
};
pub(crate) use self::{
    scope::{syntax_expr_span, syntax_type_span},
    types::lower_type,
};
pub use type_refs::collect_type_references_with_heads;

pub use analysis::{analyze_proc_body, analyze_proc_body_with_context};
pub use headers::resolve_proc_head_syntax_types;
pub use module::{typecheck_elaborated_module, typecheck_elaborated_module_headers};
use type_lowering::{
    allocator_kind_from_type_expr, lower_builtin_type_syntax, lower_type_in_scope_with_module,
    resolve_type_in_scope_with_module,
};
