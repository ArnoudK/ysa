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

pub use syntax_maps::ProcBodyAnalysisContext;

use crate::type_contains_allocator as module_type_contains_allocator;

mod ffi_boundaries;
mod gc_threads;
mod normalize;
mod syntax_maps;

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

mod block;
mod builtins;
mod calls;
mod expr;
mod expr_access;
mod expr_aggregates;
mod expr_calls;
mod expr_control;
mod expr_literals;
mod patterns;
mod place;
mod resolution;
mod scope;
mod type_refs;
mod types;

pub(crate) use self::patterns::analyze_match_pattern;
pub use self::types::format_type_syntax;
use self::{
    builtins::{
        abi_kind_for_member, allocator_kind_for_member, builtin_method_name_for_receiver,
        evaluate_builtin_call, extern_proc_type, gc_length_argument_valid, proc_value_type,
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

fn classify_runtime_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime {
        ParamMode::Comptime
    } else {
        match ty {
            Type::Type | Type::Abi | Type::Link | Type::LinkSet => ParamMode::Comptime,
            _ => ParamMode::Runtime,
        }
    }
}

fn resolve_type_in_scope(
    ty: &mut Type,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    let local_module = current_module_key(heads);
    resolve_type_in_scope_with_module(
        ty,
        container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    );
}

pub(super) fn resolve_type_in_scope_with_module(
    ty: &mut Type,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) {
    resolve_type_in_heads(ty, container_id, heads);
    let mut visiting = HashSet::new();
    resolve_type_aliases(
        ty,
        container_id,
        decl_table,
        local_module,
        module_registry,
        &mut visiting,
    );
}

fn lower_type_in_scope(
    ty: &syntax::TypeSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Type {
    let local_module = current_module_key(heads);
    lower_type_in_scope_with_module(
        ty,
        container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    )
}

fn lower_type_in_scope_with_module(
    ty: &syntax::TypeSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Type {
    TypeScopeLowerer {
        container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    }
    .lower(ty)
}

#[derive(Clone, Copy)]
struct TypeScopeLowerer<'a> {
    container_id: ContainerId,
    heads: &'a [DeclHead],
    decl_table: &'a DeclTable,
    local_module: &'a ModuleKey,
    module_registry: &'a ModuleRegistry,
}

impl TypeScopeLowerer<'_> {
    fn lower(self, ty: &syntax::TypeSyntax) -> Type {
        match ty {
            syntax::TypeSyntax::Invalid { .. } => Type::Unknown,
            syntax::TypeSyntax::Builtin { .. } => lower_type(ty),
            syntax::TypeSyntax::Named { .. } => self.lower_named(ty),
            syntax::TypeSyntax::Call { callee, args, .. } => self.lower_call(callee, args),
            syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => lower_builtin_type_in_scope(
                &builtin.kind,
                args,
                self.container_id,
                self.heads,
                self.decl_table,
                self.module_registry,
            ),
            syntax::TypeSyntax::Path { segments, .. } => lower_qualified_type_path(
                segments,
                self.container_id,
                self.decl_table,
                self.local_module,
                self.module_registry,
            ),
            syntax::TypeSyntax::Slice {
                element,
                allocator,
                zero_terminated,
                mutable,
                ..
            } => self.lower_sequence(
                element,
                allocator.as_deref(),
                *zero_terminated,
                *mutable,
                false,
            ),
            syntax::TypeSyntax::UnknownArray {
                element,
                allocator,
                zero_terminated,
                mutable,
                ..
            } => self.lower_sequence(
                element,
                allocator.as_deref(),
                *zero_terminated,
                *mutable,
                true,
            ),
            syntax::TypeSyntax::FixedArray { element, len, .. } => Type::FixedArray {
                element: Arc::new(self.lower(element)),
                len: *len,
            },
            syntax::TypeSyntax::Option { inner, .. } => Type::Option(Arc::new(self.lower(inner))),
            syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Type::ErrorUnion {
                error: Arc::new(self.lower(error)),
                payload: Arc::new(self.lower(payload)),
            },
            syntax::TypeSyntax::Pointer {
                pointee,
                mutable,
                allocator,
                ..
            } => self.lower_pointer(pointee, allocator.as_deref(), *mutable),
            syntax::TypeSyntax::Proc {
                params,
                return_type,
                ..
            } => Type::Proc {
                params: params
                    .iter()
                    .map(|param| ProcTypeParam {
                        name: param.name.clone(),
                        ty: self.lower(&param.ty),
                    })
                    .collect(),
                return_type: Arc::new(
                    return_type
                        .as_deref()
                        .map_or(Type::Unit, |ty| self.lower(ty)),
                ),
            },
        }
    }

    fn lower_named(self, ty: &syntax::TypeSyntax) -> Type {
        let mut lowered = lower_type(ty);
        self.resolve(&mut lowered);
        lowered
    }

    fn lower_call(self, callee: &[syntax::NameExprSyntax], args: &[syntax::ExprSyntax]) -> Type {
        let display = resolve_type_call_display(
            callee,
            args,
            self.container_id,
            self.decl_table,
            self.local_module,
            self.module_registry,
        );
        if let Some(resolved) = resolve_type_call_alias(
            &display,
            self.container_id,
            self.decl_table,
            self.local_module,
            self.module_registry,
        ) {
            return resolved;
        }
        let mut lowered = Type::Aggregate(AggregateType::unresolved(display));
        self.resolve(&mut lowered);
        lowered
    }

    fn lower_sequence(
        self,
        element: &syntax::TypeSyntax,
        allocator: Option<&syntax::ExprSyntax>,
        zero_terminated: bool,
        mutable: bool,
        unknown_length: bool,
    ) -> Type {
        let allocator = lower_allocator_annotation(allocator, self.container_id, self.decl_table);
        let gc_managed = matches!(allocator, Some(AllocatorKind::Gc));
        if unknown_length {
            Type::UnknownArray {
                element: Arc::new(self.lower(element)),
                zero_terminated,
                mutable,
                gc_managed,
                allocator,
            }
        } else {
            Type::Slice {
                element: Arc::new(self.lower(element)),
                zero_terminated,
                mutable,
                gc_managed,
                allocator,
            }
        }
    }

    fn lower_pointer(
        self,
        pointee: &syntax::TypeSyntax,
        allocator: Option<&syntax::ExprSyntax>,
        mutable: bool,
    ) -> Type {
        let allocator = lower_allocator_annotation(allocator, self.container_id, self.decl_table);
        Type::Pointer {
            pointee: Arc::new(self.lower(pointee)),
            mutable,
            gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
            allocator,
        }
    }

    fn resolve(self, ty: &mut Type) {
        resolve_type_in_scope_with_module(
            ty,
            self.container_id,
            self.heads,
            self.decl_table,
            self.local_module,
            self.module_registry,
        );
    }
}

fn lower_type_expr_argument(
    expr: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    let local_module = current_module_key(heads);
    lower_type_expr_argument_with_module(
        expr,
        container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    )
}

fn lower_type_expr_argument_with_module(
    expr: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    match expr {
        syntax::ExprSyntax::Name(name) => Some(lower_type_in_scope_with_module(
            &syntax::TypeSyntax::Named {
                name: name.name.clone(),
                span: name.span,
            },
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        )),
        syntax::ExprSyntax::Field(_, _) => expr_type_path_segments(expr).map(|segments| {
            lower_qualified_type_path(
                &segments,
                container_id,
                decl_table,
                local_module,
                module_registry,
            )
        }),
        syntax::ExprSyntax::Call(callee, args, _) => match callee.as_ref() {
            syntax::ExprSyntax::Builtin(builtin)
                if builtin.kind == syntax::BuiltinKind::This && args.is_empty() =>
            {
                heads
                    .iter()
                    .find_map(|head| match head {
                        DeclHead::Struct(item) if item.container_id == container_id => {
                            Some(Type::Aggregate(AggregateType {
                                decl_id: item.decl_id,
                                module_key: Some(item.canonical_path.module.clone()),
                                generated_identity: item.generated_identity.clone(),
                                name: item.name.clone().into(),
                            }))
                        }
                        _ => None,
                    })
                    .or_else(|| {
                        (container_id == ContainerId(0))
                            .then(|| Type::Module(CanonicalPath::new(local_module.clone())))
                    })
            }
            _ => {
                let callee_segments = expr_type_path_segments(callee)?;
                let display = resolve_type_call_display(
                    &callee_segments,
                    args,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                );
                if let Some(resolved) = resolve_type_call_alias(
                    &display,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                ) {
                    return Some(resolved);
                }
                let mut lowered = Type::Aggregate(AggregateType::unresolved(display));
                resolve_type_in_scope_with_module(
                    &mut lowered,
                    container_id,
                    heads,
                    decl_table,
                    local_module,
                    module_registry,
                );
                Some(lowered)
            }
        },
        syntax::ExprSyntax::Type(ty) => Some(lower_type_in_scope_with_module(
            ty,
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        )),
        _ => None,
    }
}

fn expr_type_path_segments(expr: &syntax::ExprSyntax) -> Option<Vec<syntax::NameExprSyntax>> {
    let mut current = expr;
    let mut segments = Vec::new();
    loop {
        match current {
            syntax::ExprSyntax::Name(name) => {
                segments.push(name.clone());
                segments.reverse();
                return Some(segments);
            }
            syntax::ExprSyntax::Field(base, field) => {
                segments.push(field.clone());
                current = base;
            }
            _ => return None,
        }
    }
}

fn resolve_type_call_display(
    callee: &[syntax::NameExprSyntax],
    args: &[syntax::ExprSyntax],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> String {
    let callee_name = display_name_segments(callee);
    let proc_name = resolve_proc_canonical_path_from_segments(
        callee,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )
    .map_or(callee_name, |path| {
        display_path_segments(&path.segments, ".")
    });
    let mut display = String::new();
    display.push_str(&proc_name);
    display.push('(');
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            display.push_str(", ");
        }
        display.push_str(&format_comptime_arg_syntax(arg));
    }
    display.push(')');
    display
}

trait TypePathSegment {
    fn name(&self) -> &str;
}

impl TypePathSegment for syntax::NameExprSyntax {
    fn name(&self) -> &str {
        &self.name
    }
}

impl TypePathSegment for String {
    fn name(&self) -> &str {
        self
    }
}

fn display_name_segments(segments: &[syntax::NameExprSyntax]) -> String {
    display_type_path_segments(segments)
}

fn display_type_path_segments<S: TypePathSegment>(segments: &[S]) -> String {
    let mut display = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            display.push('.');
        }
        display.push_str(segment.name());
    }
    display
}

fn lower_builtin_type_syntax(kind: &syntax::BuiltinKind, args: &[syntax::ExprSyntax]) -> Type {
    match kind {
        syntax::BuiltinKind::Conforms => Type::Type,
        syntax::BuiltinKind::Protocol if args.len() == 1 => {
            let name = expr_type_path_segments(&args[0]).map_or_else(
                || "_".to_string(),
                |segments| display_name_segments(&segments),
            );
            Type::DynamicProtocol(AggregateType::unresolved(name))
        }
        syntax::BuiltinKind::Atomic => args
            .first()
            .and_then(|arg| match arg {
                syntax::ExprSyntax::Type(ty) if args.len() == 1 => {
                    Some(Type::Atomic(Arc::new(lower_type(ty))))
                }
                _ => None,
            })
            .unwrap_or(Type::Unknown),
        _ => Type::Unknown,
    }
}

fn lower_builtin_type_in_scope(
    kind: &syntax::BuiltinKind,
    args: &[syntax::ExprSyntax],
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Type {
    match kind {
        syntax::BuiltinKind::Conforms => Type::Type,
        syntax::BuiltinKind::Protocol if args.len() == 1 => resolve_protocol_type_argument(
            &args[0],
            container_id,
            heads,
            decl_table,
            module_registry,
        )
        .map_or(Type::Unknown, Type::DynamicProtocol),
        syntax::BuiltinKind::Atomic if args.len() == 1 => lower_type_expr_argument_with_module(
            &args[0],
            container_id,
            heads,
            decl_table,
            &current_module_key(heads),
            module_registry,
        )
        .map_or(Type::Unknown, |ty| Type::Atomic(Arc::new(ty))),
        syntax::BuiltinKind::This if args.is_empty() => heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Struct(item) if item.container_id == container_id => {
                    Some(Type::Aggregate(AggregateType {
                        decl_id: item.decl_id,
                        module_key: Some(item.canonical_path.module.clone()),
                        generated_identity: item.generated_identity.clone(),
                        name: item.name.clone().into(),
                    }))
                }
                DeclHead::Struct(_)
                | DeclHead::Protocol(_)
                | DeclHead::Const(_)
                | DeclHead::Proc(_) => None,
            })
            .unwrap_or(Type::Unknown),
        _ => Type::Unknown,
    }
}

fn resolve_protocol_type_argument(
    arg: &syntax::ExprSyntax,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> Option<AggregateType> {
    let segments = expr_type_path_segments(arg)?;
    let local_module = current_module_key(heads);
    let path = resolve_proc_canonical_path_from_segments(
        &segments,
        container_id,
        decl_table,
        &local_module,
        module_registry,
    )?;
    if path.module == local_module {
        return heads.iter().find_map(|head| match head {
            DeclHead::Protocol(protocol) if protocol.canonical_path == path => {
                Some(AggregateType {
                    decl_id: protocol.decl_id,
                    module_key: Some(protocol.canonical_path.module.clone()),
                    generated_identity: None,
                    name: protocol.name.clone().into(),
                })
            }
            _ => None,
        });
    }
    let module = module_registry.get_by_module_key(&path.module)?;
    let decl = module
        .decls
        .iter()
        .find(|decl| decl.canonical_path == path)?;
    let protocol = module.protocol_heads.get(decl.decl_id)?;
    Some(AggregateType {
        decl_id: protocol.decl_id,
        module_key: Some(protocol.canonical_path.module.clone()),
        generated_identity: None,
        name: protocol.name.clone().into(),
    })
}

fn allocator_kind_from_type_expr(expr: Option<&syntax::ExprSyntax>) -> Option<AllocatorKind> {
    match expr? {
        syntax::ExprSyntax::InferredMember(name) => allocator_kind_for_member(&name.name),
        _ => None,
    }
}

fn lower_allocator_annotation(
    expr: Option<&syntax::ExprSyntax>,
    container_id: ContainerId,
    decl_table: &DeclTable,
) -> Option<AllocatorKind> {
    allocator_kind_from_type_expr_in_scope(expr, container_id, decl_table)
}

fn allocator_kind_from_type_expr_in_scope(
    expr: Option<&syntax::ExprSyntax>,
    container_id: ContainerId,
    decl_table: &DeclTable,
) -> Option<AllocatorKind> {
    match expr? {
        syntax::ExprSyntax::InferredMember(name) => allocator_kind_for_member(&name.name),
        syntax::ExprSyntax::Name(name) => decl_table
            .resolve_in_scope(container_id, &name.name)
            .and_then(|decl| decl.const_value.as_ref())
            .and_then(|value| match value {
                Value::Allocator(allocator) => Some(*allocator),
                _ => None,
            }),
        _ => None,
    }
}

fn resolve_proc_canonical_path_from_segments<S: TypePathSegment>(
    segments: &[S],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<CanonicalPath> {
    let first = segments.first()?;
    let mut member_decl = decl_table.resolve_in_scope(container_id, first.name())?;
    if segments.len() == 1 {
        return Some(proc_canonical_path(member_decl));
    }

    let mut current_ty = member_decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| member_decl.ty.clone());
    for segment in &segments[1..] {
        member_decl = match &current_ty {
            Type::Module(path) => module_registry
                .get(path)
                .and_then(|module| module.decls.resolve_member(ContainerId(0), segment.name())),
            Type::Aggregate(aggregate) => {
                let module_key = aggregate.module_key.as_ref()?;
                let lookup = if module_key == local_module {
                    Some(decl_table)
                } else {
                    module_registry
                        .get_by_module_key(module_key)
                        .map(|module| &module.decls)
                };
                lookup.and_then(|lookup| {
                    lookup
                        .get_by_id(aggregate.decl_id)
                        .and_then(|decl| lookup.resolve_member(decl.container_id, segment.name()))
                })
            }
            _ => None,
        }?;

        current_ty = member_decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| member_decl.ty.clone());
    }

    Some(proc_canonical_path(member_decl))
}

fn proc_canonical_path(decl: &DeclInfo) -> CanonicalPath {
    match decl.const_value.as_ref() {
        Some(Value::ProcRef { canonical_path, .. }) => canonical_path.clone(),
        _ => decl.canonical_path.clone(),
    }
}

fn lower_qualified_type_path<S: TypePathSegment>(
    segments: &[S],
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Type {
    let Some(first) = segments.first() else {
        return Type::Unknown;
    };
    let Some(base_decl) = decl_table.resolve_in_scope(container_id, first.name()) else {
        return Type::Aggregate(AggregateType::unresolved(display_type_path_segments(
            segments,
        )));
    };

    let mut current_ty = match base_decl.const_value.as_ref() {
        Some(Value::Type(ty)) => ty.clone(),
        _ => base_decl.ty.clone(),
    };
    for segment in &segments[1..] {
        let member_decl = match &current_ty {
            Type::Module(path) => module_registry
                .get(path)
                .and_then(|module| module.decls.resolve_member(ContainerId(0), segment.name())),
            Type::Aggregate(aggregate) => {
                let Some(module_key) = aggregate.module_key.as_ref() else {
                    return Type::Unknown;
                };
                let lookup = if module_key == local_module {
                    Some(decl_table)
                } else {
                    module_registry
                        .get_by_module_key(module_key)
                        .map(|module| &module.decls)
                };
                lookup.and_then(|lookup| {
                    lookup
                        .get_by_id(aggregate.decl_id)
                        .and_then(|decl| lookup.resolve_member(decl.container_id, segment.name()))
                })
            }
            _ => None,
        };
        let Some(member_decl) = member_decl else {
            return Type::Unknown;
        };
        current_ty = match member_decl.const_value.as_ref() {
            Some(Value::Type(ty)) => ty.clone(),
            _ => member_decl.ty.clone(),
        };
    }

    current_ty
}

fn resolve_type_aliases(
    ty: &mut Type,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
    visiting: &mut HashSet<DeclId>,
) {
    match ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. }
        | Type::Option(element) => {
            resolve_type_aliases(
                Arc::make_mut(element),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::ErrorUnion { error, payload } => {
            resolve_type_aliases(
                Arc::make_mut(error),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
            resolve_type_aliases(
                Arc::make_mut(payload),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Pointer { pointee, .. } => {
            resolve_type_aliases(
                Arc::make_mut(pointee),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Atomic(inner) => {
            resolve_type_aliases(
                Arc::make_mut(inner),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Proc {
            params,
            return_type,
            ..
        } => {
            for param in Arc::make_mut(params) {
                resolve_type_aliases(
                    &mut param.ty,
                    container_id,
                    decl_table,
                    local_module,
                    module_registry,
                    visiting,
                );
            }
            resolve_type_aliases(
                Arc::make_mut(return_type),
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        Type::Aggregate(aggregate) if !aggregate.is_resolved() => {
            resolve_aggregate_alias(
                ty,
                container_id,
                decl_table,
                local_module,
                module_registry,
                visiting,
            );
        }
        _ => {}
    }
}

fn resolve_aggregate_alias(
    ty: &mut Type,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
    visiting: &mut HashSet<DeclId>,
) {
    let original = ty.clone();
    let Type::Aggregate(aggregate) = ty else {
        return;
    };
    if let Some(segments) = split_top_level_qualified_name(&aggregate.name) {
        let mut replacement = lower_qualified_type_path(
            &segments,
            container_id,
            decl_table,
            local_module,
            module_registry,
        );
        if replacement == original {
            return;
        }
        resolve_type_aliases(
            &mut replacement,
            container_id,
            decl_table,
            local_module,
            module_registry,
            visiting,
        );
        if !matches!(replacement, Type::Unknown) {
            *ty = replacement;
            return;
        }
    }
    if let Some(canonical_name) = canonicalize_unresolved_type_call_name(
        &aggregate.name,
        container_id,
        decl_table,
        local_module,
        module_registry,
    ) {
        aggregate.name = canonical_name.into();
    }
    let decl = decl_table.resolve_in_scope(container_id, &aggregate.name);
    if decl.is_none()
        && let Some(segments) = split_top_level_qualified_name(&aggregate.name)
    {
        let mut replacement = lower_qualified_type_path(
            &segments,
            container_id,
            decl_table,
            local_module,
            module_registry,
        );
        if replacement == original {
            return;
        }
        resolve_type_aliases(
            &mut replacement,
            container_id,
            decl_table,
            local_module,
            module_registry,
            visiting,
        );
        *ty = replacement;
        return;
    }
    let Some(decl) = decl else { return };
    if !visiting.insert(decl.decl_id) {
        return;
    }
    let replacement = match decl.const_value.as_ref() {
        Some(Value::Type(ty)) => Some(ty.clone()),
        _ => match &decl.ty {
            Type::Aggregate(resolved) => Some(Type::Aggregate(resolved.clone())),
            _ => None,
        },
    };
    if let Some(mut replacement) = replacement {
        resolve_type_aliases(
            &mut replacement,
            container_id,
            decl_table,
            local_module,
            module_registry,
            visiting,
        );
        *ty = replacement;
    }
    visiting.remove(&decl.decl_id);
}

fn canonicalize_unresolved_type_call_name(
    name: &str,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<String> {
    let open = name.find('(')?;
    let close = name.rfind(')')?;
    if close < open {
        return None;
    }
    let callee = &name[..open];
    let args = &name[open + 1..close];
    let segments = split_top_level_qualified_name(callee)?;
    let canonical = resolve_proc_canonical_path_from_segments(
        &segments,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )?;
    Some(format!(
        "{}({args})",
        display_path_segments(&canonical.segments, ".")
    ))
}

fn resolve_type_call_alias(
    display: &str,
    container_id: ContainerId,
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<Type> {
    let canonical = canonicalize_unresolved_type_call_name(
        display,
        container_id,
        decl_table,
        local_module,
        module_registry,
    )
    .unwrap_or_else(|| display.to_string());
    let decl = decl_table.resolve_in_scope(container_id, &canonical)?;
    let mut resolved = match decl.const_value.as_ref() {
        Some(Value::Type(ty)) => ty.clone(),
        _ => match &decl.ty {
            Type::Aggregate(aggregate) => Type::Aggregate(aggregate.clone()),
            _ => return None,
        },
    };
    let mut visiting = HashSet::new();
    resolve_type_aliases(
        &mut resolved,
        container_id,
        decl_table,
        local_module,
        module_registry,
        &mut visiting,
    );
    Some(resolved)
}

fn split_top_level_qualified_name(name: &str) -> Option<Vec<String>> {
    let mut depth = 0usize;
    let mut current = String::new();
    let mut segments = Vec::new();
    let mut saw_separator = false;

    for ch in name.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '.' if depth == 0 => {
                if current.is_empty() {
                    return None;
                }
                saw_separator = true;
                segments.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }

    if current.is_empty() {
        return None;
    }
    segments.push(current);
    saw_separator.then_some(segments)
}

fn resolve_proc_head_types(
    head: &ProcHead,
    current_container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let local_module = current_module_key(heads);
    resolve_proc_head_types_with_module(
        head,
        current_container_id,
        heads,
        decl_table,
        &local_module,
        module_registry,
    )
}

fn resolve_proc_head_types_with_module(
    head: &ProcHead,
    current_container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let mut resolved = head.clone();
    for param in &mut resolved.params {
        resolve_protocol_constraints(
            &mut param.constraints,
            current_container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        );
        resolve_type_in_scope_with_module(
            &mut param.binding.ty,
            current_container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        );
        param.mode = classify_runtime_param_mode(resolved.comptime, &param.binding.ty);
    }
    resolve_type_in_scope_with_module(
        &mut resolved.return_type,
        current_container_id,
        heads,
        decl_table,
        local_module,
        module_registry,
    );
    resolved
}

fn resolve_protocol_constraints(
    constraints: &mut [ProtocolConstraint],
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) {
    for constraint in constraints {
        if constraint.protocol_decl_id.is_some() {
            continue;
        }
        let Some((module_key, decl_id)) = resolve_protocol_path(
            &constraint.protocol_name,
            container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        ) else {
            continue;
        };
        constraint.protocol_module_key = Some(module_key);
        constraint.protocol_decl_id = Some(decl_id);
    }
}

fn resolve_protocol_path(
    name: &str,
    container_id: ContainerId,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    local_module: &ModuleKey,
    module_registry: &ModuleRegistry,
) -> Option<(ModuleKey, DeclId)> {
    let segments = name.split('.').collect::<Vec<_>>();
    let first = *segments.first()?;
    let mut decl = decl_table.resolve_in_scope(container_id, first)?;
    let mut owner_module = local_module.clone();
    let mut current_ty = decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| decl.ty.clone());
    for segment in &segments[1..] {
        let module = match &current_ty {
            Type::Module(path) => module_registry.get(path)?,
            _ => return None,
        };
        decl = module.decls.resolve_member(ContainerId(0), segment)?;
        owner_module = decl.canonical_path.module.clone();
        current_ty = decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| decl.ty.clone());
    }
    let is_protocol = if &owner_module == local_module {
        heads.iter().any(
            |head| matches!(head, DeclHead::Protocol(protocol) if protocol.decl_id == decl.decl_id),
        )
    } else {
        module_registry
            .get_by_module_key(&owner_module)
            .and_then(|module| module.protocol_heads.get(decl.decl_id))
            .is_some()
    };
    is_protocol.then_some((owner_module, decl.decl_id))
}

/// Public resolve proc head syntax types semantic operation.
#[must_use]
pub fn resolve_proc_head_syntax_types(
    proc_syntax: &syntax::ProcSyntax,
    head: &ProcHead,
    heads: &[DeclHead],
    module_id: ModuleId,
    module_registry: &ModuleRegistry,
) -> ProcHead {
    let decl_table = collect_decl_table(heads, module_id);
    let mut resolved = head.clone();
    let specialized = head.params.len() < proc_syntax.params.len();
    let param_syntaxes = proc_syntax.params.iter().filter(|param_syntax| {
        !specialized
            || lower_type_in_scope(
                &param_syntax.ty,
                head.container_id,
                heads,
                &decl_table,
                module_registry,
            ) != Type::Type
    });
    resolved.params = param_syntaxes
        .zip(head.params.iter())
        .map(|(param_syntax, param_head)| {
            let mut param = param_head.clone();
            param.binding.ty = lower_type_in_scope(
                &param_syntax.ty,
                head.container_id,
                heads,
                &decl_table,
                module_registry,
            );
            param.mode = classify_runtime_param_mode(resolved.comptime, &param.binding.ty);
            param
        })
        .collect();
    if let Some(return_type) = &proc_syntax.return_type {
        resolved.return_type = lower_type_in_scope(
            return_type,
            head.container_id,
            heads,
            &decl_table,
            module_registry,
        );
    }
    resolved
}

/// Public typecheck elaborated module semantic operation.
#[must_use]
pub fn typecheck_elaborated_module(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    typecheck_elaborated_module_impl(syntax_module, elaborated, module_registry, true)
}

/// Public typecheck elaborated module headers semantic operation.
#[must_use]
pub fn typecheck_elaborated_module_headers(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
) -> TypedModule {
    typecheck_elaborated_module_impl(syntax_module, elaborated, module_registry, false)
}

struct ModuleTypecheckContext<'a, 'syntax, 'generated> {
    elaborated: &'generated ElaboratedModule,
    module_registry: &'a ModuleRegistry,
    source_syntaxes: &'a SourceSyntaxMaps<'syntax>,
    generated_syntaxes: &'a GeneratedSyntaxMaps<'generated>,
    analyze_proc_bodies: bool,
}

fn analyze_module_consts(
    heads: &[DeclHead],
    struct_table: &StructTable,
    decl_table: &mut DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> (HashMap<DeclId, ConstDecl>, Vec<Diagnostic>) {
    let mut typed_consts = HashMap::new();
    let mut diagnostics = Vec::new();
    let generated = heads.iter().filter_map(|head| match head {
        DeclHead::Const(const_head)
            if context
                .generated_syntaxes
                .consts
                .get(const_head.decl_id)
                .is_some() =>
        {
            Some(const_head)
        }
        _ => None,
    });
    let source = heads.iter().filter_map(|head| match head {
        DeclHead::Const(const_head)
            if context
                .generated_syntaxes
                .consts
                .get(const_head.decl_id)
                .is_none() =>
        {
            Some(const_head)
        }
        _ => None,
    });
    for const_head in generated.chain(source) {
        let Some(const_syntax) = context
            .source_syntaxes
            .consts
            .get(const_head.decl_id)
            .copied()
            .or_else(|| {
                context
                    .generated_syntaxes
                    .consts
                    .get(const_head.decl_id)
                    .copied()
            })
        else {
            typed_consts.insert(const_head.decl_id, unknown_const_decl(const_head));
            continue;
        };
        let result = analyze_const_decl(
            const_syntax,
            const_head,
            struct_table,
            decl_table,
            heads,
            context.elaborated.module_id,
            context.module_registry,
        );
        diagnostics.extend(result.diagnostics);
        insert_typed_const(decl_table, &result.decl, context.elaborated.module_id);
        typed_consts.insert(result.decl.decl_id, result.decl);
    }
    (typed_consts, diagnostics)
}

fn unknown_const_decl(head: &ConstHead) -> ConstDecl {
    ConstDecl {
        decl_id: head.decl_id,
        container_id: head.container_id,
        canonical_path: head.canonical_path.clone(),
        source_name: head.source_name,
        name: head.name.clone(),
        visibility: head.visibility,
        note: head.note.clone(),
        ty: Type::Unknown,
        value: Expr {
            expr_id: ExprId(0),
            span: head.source_name.span,
            kind: ExprKind::Int(0),
            ty: Type::Unknown,
            const_value: None,
            resolved_to: None,
        },
    }
}

fn insert_typed_const(decl_table: &mut DeclTable, decl: &ConstDecl, module_id: ModuleId) {
    decl_table.insert(DeclInfo {
        decl_id: decl.decl_id,
        module_id,
        name: decl.name.clone(),
        visibility: decl.visibility,
        owner_container_id: decl.container_id,
        container_id: decl.container_id,
        definition_span: decl.source_name.span,
        canonical_path: decl.canonical_path.clone(),
        ty: decl.ty.clone(),
        const_value: decl.value.const_value.clone(),
    });
}

fn resolve_module_heads(
    heads: &[DeclHead],
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> Vec<DeclHead> {
    heads
        .iter()
        .map(|head| match head {
            DeclHead::Struct(item) => DeclHead::Struct(Arc::new(resolve_struct_head(
                item, heads, decl_table, context,
            ))),
            DeclHead::Protocol(protocol) => {
                let mut protocol = Arc::clone(protocol);
                for method in &mut Arc::make_mut(&mut protocol).methods {
                    *method = resolve_proc_head_types(
                        method,
                        method.container_id,
                        heads,
                        decl_table,
                        context.module_registry,
                    );
                }
                DeclHead::Protocol(protocol)
            }
            DeclHead::Proc(proc) => DeclHead::Proc(Arc::new(resolve_module_proc_head(
                proc, heads, decl_table, context,
            ))),
            DeclHead::Const(_) => head.clone(),
        })
        .collect()
}

fn resolve_struct_head(
    item: &crate::StructDecl,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> crate::StructDecl {
    let mut item = item.clone();
    let generated_context = context
        .generated_syntaxes
        .structs
        .get(item.decl_id)
        .and_then(|provenance| {
            provenance_analysis_context(
                provenance,
                item.container_id,
                &context.elaborated.module_key,
                context.elaborated.module_id,
                decl_table,
                context.module_registry,
            )
        });
    for field in &mut item.fields {
        if let Some(origin) = generated_context.as_ref() {
            resolve_type_in_scope_with_module(
                &mut field.ty,
                origin.container,
                heads,
                origin.decl_table,
                origin.module,
                context.module_registry,
            );
        } else {
            resolve_type_in_scope(
                &mut field.ty,
                item.container_id,
                heads,
                decl_table,
                context.module_registry,
            );
        }
    }
    item
}

fn resolve_module_proc_head(
    proc: &ProcHead,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> ProcHead {
    let origin = context
        .generated_syntaxes
        .procs
        .get(proc.decl_id)
        .and_then(|generated| {
            generated_analysis_context(
                generated,
                proc.container_id,
                &context.elaborated.module_key,
                context.elaborated.module_id,
                decl_table,
                context.module_registry,
            )
        });
    origin.map_or_else(
        || {
            resolve_proc_head_types(
                proc,
                proc.container_id,
                heads,
                decl_table,
                context.module_registry,
            )
        },
        |origin| {
            resolve_proc_head_types_with_module(
                proc,
                origin.container,
                heads,
                origin.decl_table,
                origin.module,
                context.module_registry,
            )
        },
    )
}

fn collect_module_decls(
    heads: &[DeclHead],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    typed_consts: &mut HashMap<DeclId, ConstDecl>,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> (Vec<Decl>, Vec<Diagnostic>) {
    let mut decls = Vec::with_capacity(heads.len());
    let mut diagnostics = Vec::new();
    for head in heads {
        match head {
            DeclHead::Struct(item) => decls.push(Decl::Struct(Arc::clone(item))),
            DeclHead::Protocol(item) => decls.push(Decl::Protocol(Arc::clone(item))),
            DeclHead::Const(head) => {
                if let Some(decl) = typed_consts.remove(&head.decl_id) {
                    decls.push(Decl::Const(Arc::new(decl)));
                }
            }
            DeclHead::Proc(head) => {
                let result = typecheck_module_proc(head, heads, struct_table, decl_table, context);
                diagnostics.extend(result.diagnostics);
                decls.push(Decl::Proc(Arc::new(result.proc)));
            }
        }
    }
    (decls, diagnostics)
}

fn typecheck_module_proc(
    head: &ProcHead,
    heads: &[DeclHead],
    struct_table: &StructTable,
    decl_table: &DeclTable,
    context: &ModuleTypecheckContext<'_, '_, '_>,
) -> ProcBodyResult {
    if !context.analyze_proc_bodies {
        return normalized_empty_proc(head, heads, decl_table, context.module_registry);
    }
    let generated = context.generated_syntaxes.procs.get(head.decl_id);
    let proc_syntax = context
        .source_syntaxes
        .procs
        .get(head.decl_id)
        .copied()
        .or_else(|| generated.map(|entry| entry.syntax));
    let Some(proc_syntax) = proc_syntax else {
        return normalized_empty_proc(head, heads, decl_table, context.module_registry);
    };
    if !head.comptime
        && head
            .params
            .iter()
            .any(|param| param.mode == ParamMode::Comptime)
    {
        return ProcBodyResult {
            proc: empty_proc_decl_from_head(head),
            expr_facts: Vec::new(),
            specialization_uses: Vec::new(),
            diagnostics: Vec::new(),
        };
    }
    let origin = generated.and_then(|generated| {
        generated_analysis_context(
            generated,
            head.container_id,
            &context.elaborated.module_key,
            context.elaborated.module_id,
            decl_table,
            context.module_registry,
        )
    });
    let mut result = origin.map_or_else(
        || {
            analyze_proc_body(
                proc_syntax,
                head,
                struct_table,
                decl_table,
                heads,
                context.elaborated.module_id,
                context.module_registry,
            )
        },
        |origin| {
            analyze_proc_body_with_context(
                proc_syntax,
                head,
                struct_table,
                heads,
                origin,
                context.module_registry,
            )
        },
    );
    normalize_analyzed_proc(
        &mut result.proc,
        origin,
        heads,
        decl_table,
        context.module_registry,
    );
    result
}

fn normalized_empty_proc(
    head: &ProcHead,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let mut proc = empty_proc_decl_from_head(head);
    normalize_proc_body_types(&mut proc, heads, decl_table, module_registry);
    ProcBodyResult {
        proc,
        expr_facts: Vec::new(),
        specialization_uses: Vec::new(),
        diagnostics: Vec::new(),
    }
}

fn normalize_analyzed_proc(
    proc: &mut ProcDecl,
    origin: Option<ProcBodyAnalysisContext<'_>>,
    heads: &[DeclHead],
    decl_table: &DeclTable,
    module_registry: &ModuleRegistry,
) {
    if let Some(origin) = origin {
        normalize_proc_body_types_with_context(
            proc,
            origin.container,
            heads,
            origin.decl_table,
            origin.module,
            module_registry,
        );
    } else {
        normalize_proc_body_types(proc, heads, decl_table, module_registry);
    }
}

fn typecheck_elaborated_module_impl(
    syntax_module: &syntax::ModuleSyntax,
    elaborated: &ElaboratedModule,
    module_registry: &ModuleRegistry,
    analyze_proc_bodies: bool,
) -> TypedModule {
    let heads = elaborated_heads(elaborated);
    let mut decl_table = collect_decl_table(&heads, elaborated.module_id);
    let mut diagnostics = Vec::new();
    let mut imported_structs = StructTable::default();
    imported_structs.extend_from_module_registry(module_registry);
    let mut struct_table = collect_struct_table_from_heads_with_imports(&heads, &imported_structs);
    struct_table.extend_from(&imported_structs);
    let mut decls = Vec::with_capacity(heads.len());
    let mut source_syntaxes = collect_source_syntax_maps(syntax_module, &decl_table);
    diagnostics.append(&mut source_syntaxes.diagnostics);
    let generated_syntaxes = generated_syntax_maps(elaborated);
    let context = ModuleTypecheckContext {
        elaborated,
        module_registry,
        source_syntaxes: &source_syntaxes,
        generated_syntaxes: &generated_syntaxes,
        analyze_proc_bodies,
    };
    let (mut typed_consts, const_diagnostics) =
        analyze_module_consts(&heads, &struct_table, &mut decl_table, &context);
    diagnostics.extend(const_diagnostics);

    let resolved_heads = resolve_module_heads(&heads, &decl_table, &context);
    diagnostics.extend(validate_flags_declarations(&resolved_heads));
    diagnostics.extend(validate_protocol_constraints(&resolved_heads));
    let (exports, export_diagnostics) = crate::collect_export_decls(syntax_module, &resolved_heads);
    diagnostics.extend(export_diagnostics);
    let (global_asm, global_asm_diagnostics) = crate::collect_global_asm(syntax_module);
    diagnostics.extend(global_asm_diagnostics);
    decl_table = collect_decl_table(&resolved_heads, elaborated.module_id);
    for typed_const in typed_consts.values() {
        decl_table.insert(DeclInfo {
            decl_id: typed_const.decl_id,
            module_id: elaborated.module_id,
            name: typed_const.name.clone(),
            visibility: typed_const.visibility,
            owner_container_id: typed_const.container_id,
            container_id: typed_const.container_id,
            definition_span: typed_const.source_name.span,
            canonical_path: typed_const.canonical_path.clone(),
            ty: typed_const.ty.clone(),
            const_value: typed_const.value.const_value.clone(),
        });
    }
    struct_table = collect_struct_table_from_heads_with_imports(&resolved_heads, &imported_structs);
    struct_table.extend_from(&imported_structs);
    diagnostics.extend(validate_struct_layouts_from_heads_with_imports(
        &resolved_heads,
        &imported_structs,
    ));
    diagnostics.extend(validate_opaque_proc_signatures(
        &resolved_heads,
        &struct_table,
    ));

    let (typed_decls, body_diagnostics) = collect_module_decls(
        &resolved_heads,
        &struct_table,
        &decl_table,
        &mut typed_consts,
        &context,
    );
    decls.extend(typed_decls);
    diagnostics.extend(body_diagnostics);

    TypedModule {
        module: SemanticModule {
            module_id: elaborated.module_id,
            module_key: elaborated.module_key.clone(),
            canonical_path: elaborated.canonical_path.clone(),
            root_container: elaborated.root_container,
            package: elaborated.package.clone(),
            containers: elaborated_containers(elaborated),
            decls,
            exports,
            global_asm,
        },
        diagnostics,
    }
}

fn validate_flags_declarations(heads: &[DeclHead]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for head in heads {
        let DeclHead::Struct(item) = head else {
            continue;
        };
        let AggregateKind::Flags(repr) = item.kind else {
            continue;
        };
        if repr == crate::FlagsRepr::Invalid {
            diagnostics.push(Diagnostic::invalid_flags(
                "flags backing type must be `u8`, `u16`, `u32`, or `u64`",
                Some(item.source_name.span),
            ));
            continue;
        }
        if u32::try_from(item.fields.len()).map_or(true, |count| count > repr.bit_width()) {
            diagnostics.push(Diagnostic::invalid_flags(
                format!(
                    "flags `{}` declares {} members but `{}` provides only {} bits",
                    item.name,
                    item.fields.len(),
                    repr.storage_type().display(),
                    repr.bit_width()
                ),
                Some(item.source_name.span),
            ));
        }
        let mut names = HashSet::new();
        for field in &item.fields {
            if !names.insert(field.name.as_str()) {
                diagnostics.push(Diagnostic::invalid_flags(
                    format!("duplicate flag member `{}`", field.name),
                    Some(field.definition_span),
                ));
            }
        }
    }
    diagnostics
}

fn validate_opaque_proc_signatures(
    heads: &[DeclHead],
    struct_table: &StructTable,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let mut validate_proc = |proc: &ProcHead| {
        for param in &proc.params {
            if param.mode == ParamMode::Runtime
                && let Some(name) = direct_opaque_name(&param.binding.ty, struct_table)
            {
                diagnostics.push(Diagnostic::opaque_operation(
                    name,
                    "use as a by-value runtime parameter",
                    Some(param.binding.definition_span),
                ));
            }
        }
        if let Some(name) = direct_opaque_name(&proc.return_type, struct_table) {
            diagnostics.push(Diagnostic::opaque_operation(
                name,
                "use as a by-value runtime return type",
                Some(proc.source_name.span),
            ));
        }
    };
    for head in heads {
        match head {
            DeclHead::Proc(proc) => validate_proc(proc),
            DeclHead::Protocol(protocol) => {
                for method in &protocol.methods {
                    validate_proc(method);
                }
            }
            DeclHead::Struct(_) | DeclHead::Const(_) => {}
        }
    }
    diagnostics
}

fn direct_opaque_name(ty: &Type, struct_table: &StructTable) -> Option<String> {
    match ty {
        Type::Aggregate(aggregate) => struct_table
            .get_aggregate(aggregate)
            .filter(|info| matches!(info.kind, AggregateKind::Opaque))
            .map(|info| info.name.clone()),
        Type::Option(inner) | Type::Atomic(inner) | Type::FixedArray { element: inner, .. } => {
            direct_opaque_name(inner, struct_table)
        }
        Type::ErrorUnion { error, payload } => direct_opaque_name(error, struct_table)
            .or_else(|| direct_opaque_name(payload, struct_table)),
        _ => None,
    }
}

fn validate_protocol_constraints(heads: &[DeclHead]) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    for head in heads {
        match head {
            DeclHead::Protocol(protocol) => {
                for method in &protocol.methods {
                    validate_protocol_constraints_for_proc(method, &mut diagnostics);
                }
            }
            DeclHead::Proc(proc) => validate_protocol_constraints_for_proc(proc, &mut diagnostics),
            DeclHead::Struct(_) | DeclHead::Const(_) => {}
        }
    }
    diagnostics
}

fn validate_protocol_constraints_for_proc(proc: &ProcHead, diagnostics: &mut Vec<Diagnostic>) {
    for param in &proc.params {
        for constraint in &param.constraints {
            if param.binding.ty != Type::Type {
                diagnostics.push(Diagnostic::protocol_constraint_requires_type_param(
                    constraint.protocol_name.clone(),
                    Some(param.name.span),
                ));
            }
            if constraint.protocol_decl_id.is_none() {
                diagnostics.push(Diagnostic::unknown_protocol(
                    constraint.protocol_name.clone(),
                    Some(constraint.name.span),
                ));
            }
        }
    }
}

/// Public analyze proc body semantic operation.
#[must_use]
pub fn analyze_proc_body(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    heads: &[DeclHead],
    local_module_id: ModuleId,
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let local_module = current_module_key(heads);
    analyze_proc_body_with_context(
        proc,
        head,
        struct_table,
        heads,
        ProcBodyAnalysisContext {
            decl_table,
            module: &local_module,
            module_id: local_module_id,
            lexical_container: head.container_id,
            container: head.container_id,
        },
        module_registry,
    )
}

/// Analyzes a procedure body with an explicit lexical module and owning container context.
#[must_use]
pub fn analyze_proc_body_with_context(
    proc: &syntax::ProcSyntax,
    head: &ProcHead,
    struct_table: &StructTable,
    heads: &[DeclHead],
    analysis: ProcBodyAnalysisContext<'_>,
    module_registry: &ModuleRegistry,
) -> ProcBodyResult {
    let mut analyzer = Analyzer::default();
    let mut env = ScopeStack::new();

    for param in &head.params {
        env.insert(
            &param.binding.name,
            param.name.span,
            param.binding.ty.clone(),
            param.binding.mutable,
            param.binding.mutable,
            None,
        );
    }

    let body = analyzer.analyze_block(
        &proc.body,
        &BodyAnalysisCtx {
            struct_table,
            decl_table: analysis.decl_table,
            heads,
            local_module: analysis.module,
            local_module_id: analysis.module_id,
            module_registry,
            return_type: &head.return_type,
            give_type: None,
            loop_depth: 0,
            lexical_container_id: analysis.lexical_container,
            current_container_id: analysis.container,
            current_proc: Some(head),
            runtime_lowerable: proc_is_runtime_lowerable(head),
            in_defer: false,
        },
        &mut env,
    );
    if head.return_type != Type::Unit && !block_guarantees_exit(&body, struct_table) {
        analyzer.diagnostics.push(Diagnostic::missing_return(
            head.return_type.display(),
            Some(proc.name_span),
        ));
    }
    ProcBodyResult {
        proc: ProcDecl::from_head_with_body(head, body),
        expr_facts: analyzer.expr_facts,
        specialization_uses: analyzer.specialization_uses,
        diagnostics: analyzer.diagnostics,
    }
}

fn empty_proc_decl_from_head(head: &ProcHead) -> ProcDecl {
    ProcDecl::from_head_with_body(
        head,
        Block {
            statements: Vec::new(),
        },
    )
}

fn analyze_const_decl(
    item: &syntax::ConstSyntax,
    head: &ConstHead,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    heads: &[DeclHead],
    local_module_id: ModuleId,
    module_registry: &ModuleRegistry,
) -> ConstAnalysisResult {
    let mut analyzer = Analyzer::default();
    let env = ScopeStack::new();
    let local_module = current_module_key(heads);
    let expr_ctx = ExprAnalysisCtx {
        struct_table,
        decl_table,
        heads,
        local_module: &local_module,
        local_module_id,
        module_registry,
        lexical_container_id: head.container_id,
        current_container_id: head.container_id,
        current_proc: None,
        return_type: &Type::Unknown,
        runtime_lowerable: false,
        in_defer: false,
    };
    let mut value = analyzer.analyze_expr(&item.value, &expr_ctx, &env);
    if value.const_value.is_none()
        && let Some(mut ty) = lower_type_expr_argument(
            &item.value,
            head.container_id,
            heads,
            decl_table,
            module_registry,
        )
    {
        resolve_type_in_scope(
            &mut ty,
            head.container_id,
            heads,
            decl_table,
            module_registry,
        );
        value.ty = Type::Type;
        value.const_value = Some(Value::Type(ty));
    }
    if value.const_value.is_none() && value.ty != Type::Unknown {
        analyzer
            .diagnostics
            .push(Diagnostic::const_requires_comptime_value(
                head.name.clone(),
                Some(head.source_name.span),
            ));
    }
    ConstAnalysisResult {
        decl: ConstDecl {
            decl_id: head.decl_id,
            container_id: head.container_id,
            canonical_path: head.canonical_path.clone(),
            source_name: head.source_name,
            name: head.name.clone(),
            visibility: head.visibility,
            note: head.note.clone(),
            ty: match value.ty {
                Type::ConstFloat => Type::F64,
                _ => value.ty.clone(),
            },
            value,
        },
        diagnostics: analyzer.diagnostics,
    }
}

impl Analyzer {
    fn contextualize_expr_type(&mut self, mut expr: Expr, expected: &Type) -> Expr {
        if expr.ty == Type::ConstInt
            && let ExprKind::Binary(_, BinaryOp::BitShl | BinaryOp::BitShr, rhs) = &expr.kind
            && let Some(Value::Int(count)) = rhs.const_value.as_ref()
            && let Some(width) = integer_bit_width(expected)
            && (*count < 0 || u64::try_from(*count).map_or(true, |count| count >= u64::from(width)))
        {
            self.diagnostics.push(Diagnostic::invalid_shift_count(
                *count,
                width,
                Some(expr.span),
            ));
            expr.ty = Type::Unknown;
            expr.const_value = None;
            return expr;
        }
        if expr.ty != Type::Unknown
            && expr.ty != *expected
            && let Some(wrapped) = wrap_expr_for_expected_type(&expr, expected)
        {
            expr = wrapped;
            if let Some(fact) = self
                .expr_facts
                .iter_mut()
                .rev()
                .find(|fact| fact.expr_id == expr.expr_id)
            {
                fact.ty = expr.ty.clone();
            }
            return expr;
        }
        if expr.ty != Type::Unknown
            && expr.ty != *expected
            && types_compatible_with_value(expected, &expr.ty, expr.const_value.as_ref())
        {
            expr.ty = contextualized_compatible_type(expected, &expr.ty);
            if let Some(fact) = self
                .expr_facts
                .iter_mut()
                .rev()
                .find(|fact| fact.expr_id == expr.expr_id)
            {
                fact.ty = expr.ty.clone();
            }
        }
        expr
    }

    fn alloc_expr_id(&mut self) -> ExprId {
        let id = self.next_expr_id;
        self.next_expr_id += 1;
        ExprId(id)
    }

    fn finish_expr(&mut self, expr: Expr) -> Expr {
        self.expr_facts.push(ExprFact {
            expr_id: expr.expr_id,
            span: expression_reference_span(&expr),
            ty: expr.ty.clone(),
            const_value: expr.const_value.clone(),
            resolved_to: expr.resolved_to.clone(),
        });
        expr
    }

    fn analyze_type_argument_expr(
        &mut self,
        expr: &syntax::ExprSyntax,
        current_container_id: ContainerId,
        heads: &[DeclHead],
        decl_table: &DeclTable,
        local_module: &ModuleKey,
        module_registry: &ModuleRegistry,
    ) -> Option<Expr> {
        let mut ty = lower_type_expr_argument_with_module(
            expr,
            current_container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        )?;
        resolve_type_in_scope_with_module(
            &mut ty,
            current_container_id,
            heads,
            decl_table,
            local_module,
            module_registry,
        );
        let expr_id = self.alloc_expr_id();
        Some(self.finish_expr(Expr {
            expr_id,
            span: syntax_expr_span(expr),
            kind: ExprKind::Builtin(syntax::BuiltinKind::InternalTypeArg),
            ty: Type::Type,
            const_value: Some(Value::Type(ty)),
            resolved_to: None,
        }))
    }

    fn diagnose_runtime_only_value_use(
        &mut self,
        ty: &Type,
        span: Span,
        message: &str,
        ctx: &BodyAnalysisCtx<'_>,
    ) {
        if !ctx.runtime_lowerable || !is_compile_time_only_type(ty) {
            return;
        }

        self.diagnostics.push(Diagnostic::runtime_only_value_use(
            message,
            ty.display(),
            Some(span),
        ));
    }
}

fn contextualized_compatible_type(expected: &Type, actual: &Type) -> Type {
    match (expected, actual) {
        (
            Type::Slice {
                element,
                zero_terminated,
                mutable,
                gc_managed,
                allocator,
            },
            Type::Slice {
                element: actual_element,
                allocator: actual_allocator,
                ..
            },
        ) => Type::Slice {
            element: Arc::new(contextualized_compatible_type(element, actual_element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: allocator.or(*actual_allocator),
        },
        (
            Type::UnknownArray {
                element,
                zero_terminated,
                mutable,
                gc_managed,
                allocator,
            },
            Type::UnknownArray {
                element: actual_element,
                allocator: actual_allocator,
                ..
            },
        ) => Type::UnknownArray {
            element: Arc::new(contextualized_compatible_type(element, actual_element)),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: allocator.or(*actual_allocator),
        },
        (
            Type::Pointer {
                pointee,
                mutable,
                gc_managed,
                allocator,
            },
            Type::Pointer {
                pointee: actual_pointee,
                allocator: actual_allocator,
                ..
            },
        ) => Type::Pointer {
            pointee: Arc::new(contextualized_compatible_type(pointee, actual_pointee)),
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator: allocator.or(*actual_allocator),
        },
        (Type::Option(inner), Type::Option(actual_inner)) => Type::Option(Arc::new(
            contextualized_compatible_type(inner, actual_inner),
        )),
        (
            Type::ErrorUnion { error, payload },
            Type::ErrorUnion {
                error: actual_error,
                payload: actual_payload,
            },
        ) => Type::ErrorUnion {
            error: Arc::new(contextualized_compatible_type(error, actual_error)),
            payload: Arc::new(contextualized_compatible_type(payload, actual_payload)),
        },
        _ => expected.clone(),
    }
}

// IDE facts identify the referenced token; MIR retains the full expression span.
fn expression_reference_span(expr: &Expr) -> Span {
    match &expr.kind {
        ExprKind::Call(callee, _) => expression_reference_span(callee),
        ExprKind::Field(_, field) => {
            Span::new(expr.span.end.saturating_sub(field.len()), expr.span.end)
        }
        _ => expr.span,
    }
}
