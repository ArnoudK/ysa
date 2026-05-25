use std::{collections::HashMap, sync::Arc};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;
use ysa_target::{Target, TargetArch, TargetKind, TargetOs};

use crate::{
    builtins::resolve_import_target,
    decls::{collect_const_syntaxes, collect_proc_syntaxes},
    elaboration::{next_generated_container_id, next_generated_decl_id},
    typecheck::{lower_type, syntax_expr_span},
    *,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeValue {
    Type(Type),
    Allocator(AllocatorKind),
    Enum(String),
    Target(Target),
    TargetKind(TargetKindValue),
    TargetArch(TargetArchValue),
    TargetOs(TargetOsValue),
    Link(LinkDirective),
    LinkSet(Vec<LinkDirective>),
    Int(i64),
    Bool(bool),
    String(String),
    StructLiteral {
        fields: Vec<FieldDecl>,
        items: Vec<syntax::ItemSyntax>,
        span: Span,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeCall<'a> {
    declared: &'a DeclaredModule,
    proc_syntax: &'a syntax::ProcSyntax,
    proc_head: &'a ProcHead,
    caller_module_key: ModuleKey,
    args: Vec<ComptimeValue>,
    arg_type_syntaxes: Vec<Option<syntax::TypeSyntax>>,
    arg_displays: Vec<String>,
    call_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeStmtIr {
    Bind {
        name: String,
        value: ComptimeExprIr,
    },
    Expr(ComptimeExprIr),
    Match {
        span: Span,
        value: ComptimeExprIr,
        arms: Vec<ComptimeMatchArmIr>,
    },
    Return(ComptimeExprIr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeExprIr {
    Int(i64),
    Bool(bool),
    String(String),
    Name(String),
    Field(Box<ComptimeExprIr>, String, Span),
    StructType {
        members: Vec<ComptimeStructMemberIr>,
        span: Span,
    },
    Call {
        callee: Vec<String>,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    BuiltinCall {
        builtin: String,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    CompareEq(Box<ComptimeExprIr>, Box<ComptimeExprIr>),
    Not(Box<ComptimeExprIr>),
    Neg(Box<ComptimeExprIr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeMatchArmIr {
    pattern: syntax::MatchPatternSyntax,
    block: Vec<ComptimeStmtIr>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeFieldIr {
    name: String,
    definition_span: Span,
    mutable: bool,
    ty: ComptimeTypeIr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeStructMemberIr {
    Field(ComptimeFieldIr),
    Item(syntax::ItemSyntax),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeTypeIr {
    Named(String),
    Call {
        callee: Vec<String>,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    BuiltinCall {
        builtin: String,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    Slice {
        element: Box<ComptimeTypeIr>,
        allocator: Option<ComptimeExprIr>,
        zero_terminated: bool,
        mutable: bool,
    },
    UnknownArray {
        element: Box<ComptimeTypeIr>,
        allocator: Option<ComptimeExprIr>,
        zero_terminated: bool,
        mutable: bool,
    },
    FixedArray {
        element: Box<ComptimeTypeIr>,
        len: u64,
    },
    Option(Box<ComptimeTypeIr>),
    ErrorUnion(Box<ComptimeTypeIr>, Box<ComptimeTypeIr>),
    Pointer {
        pointee: Box<ComptimeTypeIr>,
        allocator: Option<ComptimeExprIr>,
        mutable: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeFrame {
    proc_head: ProcHead,
    scope_module: ModuleKey,
    scope_container_id: ContainerId,
    locals: HashMap<String, ComptimeValue>,
    local_type_syntaxes: HashMap<String, syntax::TypeSyntax>,
    arg_displays: Vec<String>,
    call_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum VmEffect {
    Register(RegistrationRequest),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeVmResult {
    value: ComptimeValue,
    effects: Vec<VmEffect>,
}

struct ComptimeVm<'a, 'b> {
    module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
    target: Option<Target>,
    seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
    next_decl_id: &'b mut u32,
    next_container_id: &'b mut u32,
    diagnostics: &'b mut Vec<Diagnostic>,
}

struct ComptimeCollectionCtx<'a, 'b> {
    module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
    current_declared: &'a DeclaredModule,
    seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
    next_decl_id: &'b mut u32,
    next_container_id: &'b mut u32,
    requests: &'b mut Vec<RegistrationRequest>,
    diagnostics: &'b mut Vec<Diagnostic>,
}

struct RegistrationRequestCollector<'a, 'b> {
    ctx: &'a mut ComptimeCollectionCtx<'a, 'b>,
}

#[derive(Clone, Copy)]
pub struct ComptimeModuleInput<'a> {
    pub module: &'a syntax::ModuleSyntax,
    pub declared: &'a DeclaredModule,
}

#[derive(Clone, Copy)]
struct ComptimeProcDef<'a> {
    proc_syntax: &'a syntax::ProcSyntax,
    proc_head: &'a ProcHead,
    declared: &'a DeclaredModule,
}

struct ComptimeModuleEnv<'a> {
    declared: &'a DeclaredModule,
    decl_table: DeclTable,
    proc_defs: HashMap<CanonicalPath, ComptimeProcDef<'a>>,
}

fn lower_comptime_callee(expr: &syntax::ExprSyntax) -> Option<Vec<String>> {
    match expr {
        syntax::ExprSyntax::Name(name) => Some(vec![name.name.clone()]),
        syntax::ExprSyntax::Field(base, field) => Some(
            lower_comptime_callee(base)?
                .into_iter()
                .chain(std::iter::once(field.name.clone()))
                .collect(),
        ),
        _ => None,
    }
}

pub fn collect_registration_requests_with_modules(
    current: ComptimeModuleInput<'_>,
    imported: &[ComptimeModuleInput<'_>],
) -> RequestCollectionResult {
    let mut requests = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(current.declared);
    let mut next_container_id = next_generated_container_id(current.declared);
    let mut seen_instantiations = HashMap::new();
    let mut module_envs = HashMap::new();

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, &mut diagnostics),
        );
    }

    let mut ctx = ComptimeCollectionCtx {
        module_envs: &module_envs,
        current_declared: current.declared,
        seen_instantiations: &mut seen_instantiations,
        next_decl_id: &mut next_decl_id,
        next_container_id: &mut next_container_id,
        requests: &mut requests,
        diagnostics: &mut diagnostics,
    };
    RegistrationRequestCollector::new(&mut ctx).collect_module(current.module);

    RequestCollectionResult {
        requests,
        diagnostics,
    }
}

pub fn collect_registration_requests(
    module: &syntax::ModuleSyntax,
    declared: &DeclaredModule,
) -> RequestCollectionResult {
    collect_registration_requests_with_modules(ComptimeModuleInput { module, declared }, &[])
}

pub fn collect_link_directives_with_modules(
    current: ComptimeModuleInput<'_>,
    imported: &[ComptimeModuleInput<'_>],
    target: Target,
) -> LinkCollectionResult {
    let mut directives = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(current.declared);
    let mut next_container_id = next_generated_container_id(current.declared);
    let mut seen_instantiations = HashMap::new();
    let mut module_envs = HashMap::new();

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, &mut diagnostics),
        );
    }

    let mut vm = ComptimeVm::new(
        &module_envs,
        Some(target),
        &mut seen_instantiations,
        &mut next_decl_id,
        &mut next_container_id,
        &mut diagnostics,
    );

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        let root_proc = ProcHead {
            decl_id: DeclId(u32::MAX),
            container_id: input.declared.root_container,
            canonical_path: CanonicalPath::new(input.declared.module_key.clone()),
            name: "<module>".to_string(),
            definition_span: Span::new(0, 0),
            note: None,
            comptime: true,
            params: Vec::new(),
            return_type: Type::Unit,
        };
        let frame = ComptimeFrame {
            proc_head: root_proc,
            scope_module: input.declared.module_key.clone(),
            scope_container_id: input.declared.root_container,
            locals: HashMap::new(),
            local_type_syntaxes: HashMap::new(),
            arg_displays: Vec::new(),
            call_span: Span::new(0, 0),
        };
        let mut effects = Vec::new();
        for item in &input.module.items {
            let syntax::ItemSyntax::Directive(directive) = item else {
                continue;
            };
            let Some(resolved) = vm.collect_link_directives(&directive.expr, &frame, &mut effects)
            else {
                continue;
            };
            directives.extend(resolved);
        }
    }

    LinkCollectionResult {
        directives,
        diagnostics,
    }
}

fn build_comptime_module_env<'a>(
    input: ComptimeModuleInput<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) -> ComptimeModuleEnv<'a> {
    let mut decl_table = collect_decl_table(input.declared.source_heads.iter());
    let const_syntaxes = collect_const_syntaxes(input.module);
    let const_heads = input
        .declared
        .source_heads
        .iter()
        .filter_map(|head| match head {
            DeclHead::Const(head) => Some(head),
            DeclHead::Protocol(_) | DeclHead::Struct(_) | DeclHead::Proc(_) => None,
        })
        .collect::<Vec<_>>();

    for (const_syntax, const_head) in const_syntaxes.into_iter().zip(const_heads.into_iter()) {
        if let Some(value) =
            comptime_decl_const_value(&const_syntax.value, const_head, input.declared, diagnostics)
        {
            let ty = match &value {
                Value::Type(ty) => ty.clone(),
                _ => continue,
            };
            decl_table.update_value(const_head.decl_id, ty, Some(value));
        }
    }

    let proc_syntaxes = collect_proc_syntaxes(input.module);
    let proc_heads = input
        .declared
        .source_heads
        .iter()
        .filter_map(|head| match head {
            DeclHead::Proc(head) => Some(head),
            DeclHead::Protocol(_) | DeclHead::Struct(_) | DeclHead::Const(_) => None,
        })
        .collect::<Vec<_>>();
    let proc_defs = proc_syntaxes
        .iter()
        .zip(proc_heads.iter().copied())
        .filter_map(|(proc_syntax, proc_head)| {
            proc_head.comptime.then_some((
                proc_head.canonical_path.clone(),
                ComptimeProcDef {
                    proc_syntax,
                    proc_head,
                    declared: input.declared,
                },
            ))
        })
        .collect();

    ComptimeModuleEnv {
        declared: input.declared,
        decl_table,
        proc_defs,
    }
}

fn comptime_decl_const_value(
    expr: &syntax::ExprSyntax,
    const_head: &ConstHead,
    declared: &DeclaredModule,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Value> {
    match expr {
        syntax::ExprSyntax::Call(callee, args) => match callee.as_ref() {
            syntax::ExprSyntax::Builtin(builtin) if builtin.name == "import" => {
                let [syntax::ExprSyntax::String(target, span)] = args.as_slice() else {
                    diagnostics.push(Diagnostic::error(
                        "@import expects one string argument",
                        Some(syntax_expr_span(expr)),
                    ));
                    return None;
                };
                let module_key =
                    resolve_import_target(&declared.module_key, target, *span, diagnostics)?;
                let path = CanonicalPath::new(module_key);
                Some(Value::Type(Type::Module(path)))
            }
            syntax::ExprSyntax::Builtin(builtin) if builtin.name == "This" => {
                let ty = this_type_for_container(const_head.container_id, declared)?;
                Some(Value::Type(ty))
            }
            _ => None,
        },
        _ => None,
    }
}

fn this_type_for_container(container_id: ContainerId, declared: &DeclaredModule) -> Option<Type> {
    if container_id == declared.root_container {
        return Some(Type::Module(CanonicalPath::new(
            declared.module_key.clone(),
        )));
    }

    let container = declared
        .containers
        .iter()
        .find(|container| container.container_id == container_id)?;
    let decl_id = container.decl_id?;
    declared.source_heads.iter().find_map(|head| match head {
        DeclHead::Struct(item) if item.decl_id == decl_id => Some(Type::Aggregate(AggregateType {
            decl_id: item.decl_id,
            module_key: Some(item.canonical_path.module.clone()),
            name: item.name.clone(),
        })),
        DeclHead::Protocol(_) | DeclHead::Const(_) | DeclHead::Proc(_) | DeclHead::Struct(_) => {
            None
        }
    })
}

fn resolve_comptime_proc<'a>(
    module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
    current_module: &ModuleKey,
    container_id: ContainerId,
    callee: &[String],
) -> Option<ComptimeProcDef<'a>> {
    let first = callee.first()?;
    let current_env = module_envs.get(current_module)?;
    let mut member_decl = current_env
        .decl_table
        .resolve_in_scope(container_id, first)?;
    if callee.len() == 1 {
        return current_env
            .proc_defs
            .get(&member_decl.canonical_path)
            .copied();
    }

    let mut current_ty = member_decl
        .const_value
        .as_ref()
        .and_then(|value| match value {
            Value::Type(ty) => Some(ty.clone()),
            _ => None,
        })
        .unwrap_or_else(|| member_decl.ty.clone());
    let mut current_module_key = member_decl.canonical_path.module.clone();

    for segment in &callee[1..] {
        member_decl = match &current_ty {
            Type::Module(path) => module_envs
                .get(&path.module)
                .and_then(|env| env.decl_table.resolve_member(ContainerId(0), segment)),
            Type::Aggregate(aggregate) => {
                let module_key = aggregate
                    .module_key
                    .clone()
                    .unwrap_or_else(|| current_module_key.clone());
                let env = module_envs.get(&module_key)?;
                let decl = env.decl_table.get_by_id(aggregate.decl_id)?;
                env.decl_table.resolve_member(decl.container_id, segment)
            }
            _ => None,
        }?;

        current_module_key = member_decl.canonical_path.module.clone();
        current_ty = member_decl
            .const_value
            .as_ref()
            .and_then(|value| match value {
                Value::Type(ty) => Some(ty.clone()),
                _ => None,
            })
            .unwrap_or_else(|| member_decl.ty.clone());
    }

    module_envs
        .get(&current_module_key)?
        .proc_defs
        .get(&member_decl.canonical_path)
        .copied()
}

fn call_declared_module<'a>(
    frame: &ComptimeFrame,
    module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
) -> &'a DeclaredModule {
    module_envs
        .get(&frame.scope_module)
        .map(|env| env.declared)
        .unwrap_or_else(|| {
            panic!(
                "missing comptime module env for `{}`",
                frame.scope_module.display()
            )
        })
}

fn collect_comptime_call(
    callee: &[String],
    container_id: ContainerId,
    args: &[syntax::ExprSyntax],
    span: Span,
    report_unknown: bool,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) {
    let requested_display = format!(
        "{}({})",
        callee.join("."),
        args.iter()
            .map(format_comptime_arg_syntax)
            .collect::<Vec<_>>()
            .join(", ")
    );
    let Some(target) = resolve_comptime_proc(
        ctx.module_envs,
        &ctx.current_declared.module_key,
        container_id,
        callee,
    ) else {
        if report_unknown {
            ctx.diagnostics.push(Diagnostic::error(
                format!("unknown comptime proc `{}`", callee.join(".")),
                Some(span),
            ));
        }
        return;
    };

    let mut vm = ComptimeVm::new(
        ctx.module_envs,
        None,
        ctx.seen_instantiations,
        ctx.next_decl_id,
        ctx.next_container_id,
        ctx.diagnostics,
    );
    let frame = ComptimeFrame {
        proc_head: target.proc_head.clone(),
        scope_module: ctx.current_declared.module_key.clone(),
        scope_container_id: container_id,
        locals: HashMap::new(),
        local_type_syntaxes: HashMap::new(),
        arg_displays: Vec::new(),
        call_span: span,
    };
    let mut arg_effects = Vec::new();
    let Some(call_args) = args
        .iter()
        .map(|arg| {
            let ir = lower_comptime_expr(arg)?;
            vm.eval_expr(&ir, &frame, &mut arg_effects)
        })
        .collect::<Option<Vec<_>>>()
    else {
        ctx.diagnostics.push(Diagnostic::error(
            format!("could not resolve comptime arguments for `{requested_display}`"),
            Some(span),
        ));
        return;
    };
    let arg_displays = args
        .iter()
        .map(format_comptime_arg_syntax)
        .collect::<Vec<_>>();
    let display = comptime_instantiation_display(target.proc_head, &arg_displays);
    if ctx.seen_instantiations.contains_key(&display) {
        return;
    }
    ctx.requests.extend(vm_effects_to_requests(arg_effects));
    let call = ComptimeCall {
        declared: target.declared,
        proc_syntax: target.proc_syntax,
        proc_head: target.proc_head,
        caller_module_key: ctx.current_declared.module_key.clone(),
        args: call_args,
        arg_type_syntaxes: args
            .iter()
            .map(type_syntax_from_comptime_arg_syntax)
            .collect(),
        arg_displays,
        call_span: span,
    };
    let Some(eval_result) = evaluate_comptime_call(
        &call,
        ctx.module_envs,
        ctx.seen_instantiations,
        ctx.next_decl_id,
        ctx.next_container_id,
        ctx.diagnostics,
    ) else {
        ctx.diagnostics.push(Diagnostic::error(
            format!("could not evaluate comptime proc `{display}`"),
            Some(span),
        ));
        return;
    };
    let ComptimeVmResult { value, effects } = eval_result;
    match value {
        ComptimeValue::Type(Type::Aggregate(_)) => {
            ctx.requests.extend(vm_effects_to_requests(effects));
        }
        ref other => {
            ctx.diagnostics.push(Diagnostic::error(
                format!(
                    "comptime proc `{display}` returned `{}` where a struct type was required",
                    display_comptime_value(other)
                ),
                Some(span),
            ));
        }
    }
}

fn evaluate_comptime_call(
    call: &ComptimeCall<'_>,
    module_envs: &HashMap<ModuleKey, ComptimeModuleEnv<'_>>,
    seen_instantiations: &mut HashMap<String, (DeclId, ContainerId)>,
    next_decl_id: &mut u32,
    next_container_id: &mut u32,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ComptimeVmResult> {
    let display = comptime_instantiation_display(call.proc_head, &call.arg_displays);
    let public_canonical_path = CanonicalPath {
        module: call.caller_module_key.clone(),
        segments: call.proc_head.canonical_path.segments.clone(),
        instantiation: Some(call.arg_displays.join(",")),
    };
    let mut vm = ComptimeVm::new(
        module_envs,
        None,
        seen_instantiations,
        next_decl_id,
        next_container_id,
        diagnostics,
    );
    let mut result = vm.execute_call(call)?;
    if let ComptimeValue::StructLiteral {
        fields,
        items,
        span,
    } = result.value.clone()
    {
        let frame = ComptimeFrame {
            proc_head: call.proc_head.clone(),
            scope_module: call.proc_head.canonical_path.module.clone(),
            scope_container_id: call.proc_head.container_id,
            locals: call
                .proc_head
                .params
                .iter()
                .zip(call.args.iter())
                .map(|(param, arg)| (param.binding.name.clone(), arg.clone()))
                .collect(),
            local_type_syntaxes: call
                .proc_head
                .params
                .iter()
                .zip(call.arg_type_syntaxes.iter())
                .filter_map(|(param, ty)| Some((param.binding.name.clone(), ty.clone()?)))
                .collect(),
            arg_displays: call.arg_displays.clone(),
            call_span: call.call_span,
        };
        result.value = vm.instantiate_struct_literal(
            display,
            fields,
            items,
            &frame,
            span,
            public_canonical_path,
            call_provenance(call),
            &mut result.effects,
        );
    } else if let ComptimeValue::Type(Type::Aggregate(aggregate)) = result.value.clone() {
        if aggregate.name != display {
            rewrite_exported_local_struct(
                &mut result.effects,
                &mut vm,
                &aggregate,
                &display,
                &public_canonical_path,
            );
            if let Some((decl_id, _)) = vm.seen_instantiations.get(&display).copied() {
                result.value = ComptimeValue::Type(Type::Aggregate(AggregateType {
                    decl_id,
                    module_key: Some(public_canonical_path.module.clone()),
                    name: display,
                }));
            }
        }
    }
    Some(result)
}

fn rewrite_exported_local_struct(
    effects: &mut [VmEffect],
    vm: &mut ComptimeVm<'_, '_>,
    aggregate: &AggregateType,
    public_name: &str,
    public_canonical_path: &CanonicalPath,
) {
    let Some((decl_id, container_id)) = vm
        .seen_instantiations
        .values()
        .copied()
        .find(|(decl_id, _)| *decl_id == aggregate.decl_id)
    else {
        return;
    };
    let public_ty = Type::Aggregate(AggregateType {
        decl_id,
        module_key: Some(public_canonical_path.module.clone()),
        name: public_name.to_string(),
    });
    let original_ty = Type::Aggregate(aggregate.clone());
    for effect in effects.iter_mut() {
        let VmEffect::Register(request) = effect;
        match request {
            RegistrationRequest::Struct {
                head, container, ..
            } if head.decl_id == decl_id => {
                head.name = public_name.to_string();
                head.canonical_path = public_canonical_path.clone();
                rewrite_type_aggregate_name(
                    &mut Type::Aggregate(AggregateType {
                        decl_id: head.decl_id,
                        module_key: Some(public_canonical_path.module.clone()),
                        name: head.name.clone(),
                    }),
                    &original_ty,
                    &public_ty,
                );
                for field in &mut head.fields {
                    rewrite_type_aggregate_name(&mut field.ty, &original_ty, &public_ty);
                }
                container.name = Some(public_name.to_string());
                container.canonical_path = public_canonical_path.clone();
            }
            RegistrationRequest::Proc { head, .. } if head.container_id == container_id => {
                head.canonical_path = public_canonical_path.child(&head.name);
                for param in &mut head.params {
                    rewrite_type_aggregate_name(&mut param.binding.ty, &original_ty, &public_ty);
                }
                rewrite_type_aggregate_name(&mut head.return_type, &original_ty, &public_ty);
            }
            RegistrationRequest::Const { head, .. } if head.container_id == container_id => {
                head.canonical_path = public_canonical_path.child(&head.name);
            }
            RegistrationRequest::ContainerMember { .. }
            | RegistrationRequest::Struct { .. }
            | RegistrationRequest::Proc { .. }
            | RegistrationRequest::Const { .. } => {}
        }
    }
    vm.seen_instantiations
        .insert(public_name.to_string(), (decl_id, container_id));
}

fn rewrite_type_aggregate_name(ty: &mut Type, from: &Type, to: &Type) {
    match ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => {
            rewrite_type_aggregate_name(Arc::make_mut(element), from, to);
        }
        Type::Option(inner) => {
            rewrite_type_aggregate_name(Arc::make_mut(inner), from, to);
        }
        Type::ErrorUnion { error, payload } => {
            rewrite_type_aggregate_name(Arc::make_mut(error), from, to);
            rewrite_type_aggregate_name(Arc::make_mut(payload), from, to);
        }
        Type::Pointer { pointee, .. } => {
            rewrite_type_aggregate_name(Arc::make_mut(pointee), from, to);
        }
        _ if ty == from => {
            *ty = to.clone();
        }
        _ => {}
    }
}

fn lower_comptime_body(body: &syntax::BlockSyntax) -> Option<Vec<ComptimeStmtIr>> {
    body.statements
        .iter()
        .map(lower_comptime_stmt)
        .collect::<Option<Vec<_>>>()
}

fn lower_comptime_stmt(statement: &syntax::StmtSyntax) -> Option<ComptimeStmtIr> {
    match statement {
        syntax::StmtSyntax::Binding(binding) => Some(ComptimeStmtIr::Bind {
            name: binding.name.clone(),
            value: lower_comptime_expr(&binding.value)?,
        }),
        syntax::StmtSyntax::Expr(expr) => Some(ComptimeStmtIr::Expr(lower_comptime_expr(expr)?)),
        syntax::StmtSyntax::Match(match_stmt) => Some(ComptimeStmtIr::Match {
            span: syntax_expr_span(&match_stmt.value),
            value: lower_comptime_expr(&match_stmt.value)?,
            arms: match_stmt
                .arms
                .iter()
                .map(|arm| {
                    Some(ComptimeMatchArmIr {
                        pattern: arm.pattern.clone(),
                        block: lower_comptime_body(&arm.block)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
        }),
        syntax::StmtSyntax::Return(Some(expr)) => {
            Some(ComptimeStmtIr::Return(lower_comptime_expr(expr)?))
        }
        syntax::StmtSyntax::Return(None)
        | syntax::StmtSyntax::Give(_)
        | syntax::StmtSyntax::Assign(_)
        | syntax::StmtSyntax::For(_)
        | syntax::StmtSyntax::While(_)
        | syntax::StmtSyntax::Defer(_)
        | syntax::StmtSyntax::Break(_)
        | syntax::StmtSyntax::Continue(_) => None,
    }
}

fn lower_comptime_expr(expr: &syntax::ExprSyntax) -> Option<ComptimeExprIr> {
    match expr {
        syntax::ExprSyntax::Int(value, _) => Some(ComptimeExprIr::Int(*value)),
        syntax::ExprSyntax::Float(_, _) => None,
        syntax::ExprSyntax::Bool(value, _) => Some(ComptimeExprIr::Bool(*value)),
        syntax::ExprSyntax::String(value, _) => Some(ComptimeExprIr::String(value.clone())),
        syntax::ExprSyntax::Name(name) => Some(ComptimeExprIr::Name(name.name.clone())),
        syntax::ExprSyntax::InferredMember(name) => {
            Some(ComptimeExprIr::Name(format!(".{}", name.name)))
        }
        syntax::ExprSyntax::Type(_) => None,
        syntax::ExprSyntax::Field(base, field) => Some(ComptimeExprIr::Field(
            Box::new(lower_comptime_expr(base)?),
            field.name.clone(),
            field.span,
        )),
        syntax::ExprSyntax::StructType(members, span) => Some(ComptimeExprIr::StructType {
            members: members
                .iter()
                .map(|member| match member {
                    syntax::StructMemberSyntax::Field(field) => {
                        Some(ComptimeStructMemberIr::Field(ComptimeFieldIr {
                            name: field.name.clone(),
                            definition_span: field.name_span,
                            mutable: field.mutable,
                            ty: lower_comptime_type(&field.ty)?,
                        }))
                    }
                    syntax::StructMemberSyntax::Item(item) => {
                        Some(ComptimeStructMemberIr::Item(item.clone()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::ExprSyntax::Call(callee, args) => {
            let args = args
                .iter()
                .map(lower_comptime_expr)
                .collect::<Option<Vec<_>>>()?;
            match callee.as_ref() {
                syntax::ExprSyntax::Builtin(builtin) => Some(ComptimeExprIr::BuiltinCall {
                    builtin: builtin.name.clone(),
                    args,
                    span: syntax_expr_span(expr),
                }),
                _ => Some(ComptimeExprIr::Call {
                    callee: lower_comptime_callee(callee)?,
                    args,
                    span: syntax_expr_span(expr),
                }),
            }
        }
        syntax::ExprSyntax::Binary(lhs, syntax::BinaryOpSyntax::Eq, rhs, _) => {
            Some(ComptimeExprIr::CompareEq(
                Box::new(lower_comptime_expr(lhs)?),
                Box::new(lower_comptime_expr(rhs)?),
            ))
        }
        syntax::ExprSyntax::Neg(expr, _) => {
            Some(ComptimeExprIr::Neg(Box::new(lower_comptime_expr(expr)?)))
        }
        syntax::ExprSyntax::Not(expr, _) => {
            Some(ComptimeExprIr::Not(Box::new(lower_comptime_expr(expr)?)))
        }
        syntax::ExprSyntax::StructValue(_, _, _)
        | syntax::ExprSyntax::ArrayValue(_, _)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::AddressOf(_, _)
        | syntax::ExprSyntax::Deref(_, _)
        | syntax::ExprSyntax::Index(_, _, _)
        | syntax::ExprSyntax::SliceRange { .. }
        | syntax::ExprSyntax::TagValue(_, _, _)
        | syntax::ExprSyntax::Try(_, _)
        | syntax::ExprSyntax::OrElse(_, _, _)
        | syntax::ExprSyntax::Catch { .. }
        | syntax::ExprSyntax::Binary(_, _, _, _) => None,
    }
}

fn lower_comptime_type(ty: &syntax::TypeSyntax) -> Option<ComptimeTypeIr> {
    match ty {
        syntax::TypeSyntax::Named { name, .. } => Some(ComptimeTypeIr::Named(name.clone())),
        syntax::TypeSyntax::Path { segments, .. } => Some(ComptimeTypeIr::Named(
            segments
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
        )),
        syntax::TypeSyntax::Call {
            callee, args, span, ..
        } => Some(ComptimeTypeIr::Call {
            callee: callee.iter().map(|segment| segment.name.clone()).collect(),
            args: args
                .iter()
                .map(lower_comptime_expr)
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::TypeSyntax::BuiltinCall {
            builtin,
            args,
            span,
        } => Some(ComptimeTypeIr::BuiltinCall {
            builtin: builtin.name.clone(),
            args: args
                .iter()
                .map(lower_comptime_expr)
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::TypeSyntax::Slice {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(ComptimeTypeIr::Slice {
            element: Box::new(lower_comptime_type(element)?),
            allocator: match allocator {
                Some(expr) => Some(lower_comptime_expr(expr)?),
                None => None,
            },
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        syntax::TypeSyntax::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(ComptimeTypeIr::UnknownArray {
            element: Box::new(lower_comptime_type(element)?),
            allocator: match allocator {
                Some(expr) => Some(lower_comptime_expr(expr)?),
                None => None,
            },
            zero_terminated: *zero_terminated,
            mutable: *mutable,
        }),
        syntax::TypeSyntax::FixedArray { element, len, .. } => Some(ComptimeTypeIr::FixedArray {
            element: Box::new(lower_comptime_type(element)?),
            len: *len,
        }),
        syntax::TypeSyntax::Option { inner, .. } => Some(ComptimeTypeIr::Option(Box::new(
            lower_comptime_type(inner)?,
        ))),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Some(ComptimeTypeIr::ErrorUnion(
            Box::new(lower_comptime_type(error)?),
            Box::new(lower_comptime_type(payload)?),
        )),
        syntax::TypeSyntax::Pointer {
            pointee,
            allocator,
            mutable,
            ..
        } => Some(ComptimeTypeIr::Pointer {
            pointee: Box::new(lower_comptime_type(pointee)?),
            allocator: match allocator {
                Some(expr) => Some(lower_comptime_expr(expr)?),
                None => None,
            },
            mutable: *mutable,
        }),
        syntax::TypeSyntax::Proc { .. } => None,
    }
}

fn instantiate_const_syntax(
    item: &syntax::ConstSyntax,
    frame: &ComptimeFrame,
) -> syntax::ConstSyntax {
    syntax::ConstSyntax {
        name: item.name.clone(),
        name_span: item.name_span,
        note: item.note.clone(),
        value: instantiate_expr_syntax(&item.value, frame),
    }
}

fn instantiate_proc_syntax(proc: &syntax::ProcSyntax, frame: &ComptimeFrame) -> syntax::ProcSyntax {
    syntax::ProcSyntax {
        name: proc.name.clone(),
        name_span: proc.name_span,
        note: proc.note.clone(),
        comptime: proc.comptime,
        params: proc
            .params
            .iter()
            .map(|param| syntax::ParamSyntax {
                mutable: param.mutable,
                name: param.name.clone(),
                name_span: param.name_span,
                ty: instantiate_type_syntax(&param.ty, frame),
            })
            .collect(),
        params_trailing_comma: proc.params_trailing_comma,
        return_type: proc
            .return_type
            .as_ref()
            .map(|ty| instantiate_type_syntax(ty, frame)),
        body: instantiate_block_syntax(&proc.body, frame),
    }
}

pub fn instantiate_proc_syntax_with_type_args(
    proc: &syntax::ProcSyntax,
    proc_head: &ProcHead,
    type_args: &[(String, Type)],
    call_span: Span,
) -> syntax::ProcSyntax {
    let locals = type_args
        .iter()
        .map(|(name, ty)| (name.clone(), ComptimeValue::Type(ty.clone())))
        .collect();
    let frame = ComptimeFrame {
        proc_head: proc_head.clone(),
        scope_module: proc_head.canonical_path.module.clone(),
        scope_container_id: proc_head.container_id,
        locals,
        local_type_syntaxes: type_args
            .iter()
            .filter_map(|(name, ty)| Some((name.clone(), type_syntax_from_semantic_type(ty)?)))
            .collect(),
        arg_displays: type_args
            .iter()
            .map(|(_, ty)| ty.display())
            .collect::<Vec<_>>(),
        call_span,
    };
    instantiate_proc_syntax(proc, &frame)
}

fn instantiate_block_syntax(
    block: &syntax::BlockSyntax,
    frame: &ComptimeFrame,
) -> syntax::BlockSyntax {
    syntax::BlockSyntax {
        statements: block
            .statements
            .iter()
            .map(|statement| instantiate_stmt_syntax(statement, frame))
            .collect(),
    }
}

fn instantiate_stmt_syntax(
    statement: &syntax::StmtSyntax,
    frame: &ComptimeFrame,
) -> syntax::StmtSyntax {
    match statement {
        syntax::StmtSyntax::Binding(binding) => {
            syntax::StmtSyntax::Binding(syntax::BindingSyntax {
                reassignable: binding.reassignable,
                mutable: binding.mutable,
                name: binding.name.clone(),
                name_span: binding.name_span,
                note: binding.note.clone(),
                ty: binding
                    .ty
                    .as_ref()
                    .map(|ty| instantiate_type_syntax(ty, frame)),
                value: instantiate_expr_syntax(&binding.value, frame),
            })
        }
        syntax::StmtSyntax::Assign(assign) => syntax::StmtSyntax::Assign(syntax::AssignSyntax {
            target: instantiate_place_syntax(&assign.target, frame),
            value: instantiate_expr_syntax(&assign.value, frame),
        }),
        syntax::StmtSyntax::Match(match_stmt) => syntax::StmtSyntax::Match(syntax::MatchSyntax {
            value: instantiate_expr_syntax(&match_stmt.value, frame),
            arms: match_stmt
                .arms
                .iter()
                .map(|arm| syntax::MatchArmSyntax {
                    pattern: arm.pattern.clone(),
                    block: instantiate_block_syntax(&arm.block, frame),
                })
                .collect(),
        }),
        syntax::StmtSyntax::For(for_stmt) => syntax::StmtSyntax::For(syntax::ForSyntax {
            source: match &for_stmt.source {
                syntax::ForSourceSyntax::Expr(expr) => {
                    syntax::ForSourceSyntax::Expr(instantiate_expr_syntax(expr, frame))
                }
                syntax::ForSourceSyntax::Range {
                    start,
                    end,
                    inclusive,
                } => syntax::ForSourceSyntax::Range {
                    start: instantiate_expr_syntax(start, frame),
                    end: instantiate_expr_syntax(end, frame),
                    inclusive: *inclusive,
                },
            },
            bindings: for_stmt.bindings.clone(),
            body: instantiate_block_syntax(&for_stmt.body, frame),
        }),
        syntax::StmtSyntax::While(while_stmt) => syntax::StmtSyntax::While(syntax::WhileSyntax {
            condition: instantiate_expr_syntax(&while_stmt.condition, frame),
            body: instantiate_block_syntax(&while_stmt.body, frame),
        }),
        syntax::StmtSyntax::Defer(block) => {
            syntax::StmtSyntax::Defer(instantiate_block_syntax(block, frame))
        }
        syntax::StmtSyntax::Break(span) => syntax::StmtSyntax::Break(*span),
        syntax::StmtSyntax::Continue(span) => syntax::StmtSyntax::Continue(*span),
        syntax::StmtSyntax::Give(expr) => {
            syntax::StmtSyntax::Give(instantiate_expr_syntax(expr, frame))
        }
        syntax::StmtSyntax::Return(expr) => syntax::StmtSyntax::Return(
            expr.as_ref()
                .map(|expr| instantiate_expr_syntax(expr, frame)),
        ),
        syntax::StmtSyntax::Expr(expr) => {
            syntax::StmtSyntax::Expr(instantiate_expr_syntax(expr, frame))
        }
    }
}

fn instantiate_place_syntax(
    place: &syntax::PlaceSyntax,
    frame: &ComptimeFrame,
) -> syntax::PlaceSyntax {
    syntax::PlaceSyntax {
        root: place.root.clone(),
        root_span: place.root_span,
        projections: place
            .projections
            .iter()
            .map(|projection| match projection {
                syntax::PlaceProjectionSyntax::Deref(span) => {
                    syntax::PlaceProjectionSyntax::Deref(*span)
                }
                syntax::PlaceProjectionSyntax::Field(name, span) => {
                    syntax::PlaceProjectionSyntax::Field(name.clone(), *span)
                }
                syntax::PlaceProjectionSyntax::Index(expr, span) => {
                    syntax::PlaceProjectionSyntax::Index(
                        instantiate_expr_syntax(expr, frame),
                        *span,
                    )
                }
            })
            .collect(),
    }
}

fn instantiate_type_syntax(ty: &syntax::TypeSyntax, frame: &ComptimeFrame) -> syntax::TypeSyntax {
    match ty {
        syntax::TypeSyntax::Named { name, span } => frame
            .locals
            .get(name)
            .and_then(comptime_value_to_type_syntax)
            .or_else(|| frame.local_type_syntaxes.get(name).cloned())
            .unwrap_or_else(|| syntax::TypeSyntax::Named {
                name: name.clone(),
                span: *span,
            }),
        syntax::TypeSyntax::Path { segments, span } => syntax::TypeSyntax::Path {
            segments: segments.clone(),
            span: *span,
        },
        syntax::TypeSyntax::Call {
            callee,
            callee_span,
            args,
            span,
        } => syntax::TypeSyntax::Call {
            callee: callee.clone(),
            callee_span: *callee_span,
            args: args
                .iter()
                .map(|arg| instantiate_expr_syntax(arg, frame))
                .collect(),
            span: *span,
        },
        syntax::TypeSyntax::BuiltinCall {
            builtin,
            args,
            span,
        } => syntax::TypeSyntax::BuiltinCall {
            builtin: builtin.clone(),
            args: args
                .iter()
                .map(|arg| instantiate_expr_syntax(arg, frame))
                .collect(),
            span: *span,
        },
        syntax::TypeSyntax::Slice {
            span,
            allocator,
            zero_terminated,
            mutable,
            element,
        } => syntax::TypeSyntax::Slice {
            span: *span,
            allocator: allocator
                .as_ref()
                .map(|expr| Box::new(instantiate_expr_syntax(expr, frame))),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(instantiate_type_syntax(element, frame)),
        },
        syntax::TypeSyntax::UnknownArray {
            span,
            allocator,
            zero_terminated,
            mutable,
            element,
        } => syntax::TypeSyntax::UnknownArray {
            span: *span,
            allocator: allocator
                .as_ref()
                .map(|expr| Box::new(instantiate_expr_syntax(expr, frame))),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(instantiate_type_syntax(element, frame)),
        },
        syntax::TypeSyntax::FixedArray { span, len, element } => syntax::TypeSyntax::FixedArray {
            span: *span,
            len: *len,
            element: Box::new(instantiate_type_syntax(element, frame)),
        },
        syntax::TypeSyntax::Option { span, inner } => syntax::TypeSyntax::Option {
            span: *span,
            inner: Box::new(instantiate_type_syntax(inner, frame)),
        },
        syntax::TypeSyntax::ErrorUnion {
            span,
            error,
            payload,
        } => syntax::TypeSyntax::ErrorUnion {
            span: *span,
            error: Box::new(instantiate_type_syntax(error, frame)),
            payload: Box::new(instantiate_type_syntax(payload, frame)),
        },
        syntax::TypeSyntax::Pointer {
            span,
            allocator,
            mutable,
            pointee,
        } => syntax::TypeSyntax::Pointer {
            span: *span,
            allocator: allocator
                .as_ref()
                .map(|expr| Box::new(instantiate_expr_syntax(expr, frame))),
            mutable: *mutable,
            pointee: Box::new(instantiate_type_syntax(pointee, frame)),
        },
        syntax::TypeSyntax::Proc {
            span,
            params,
            params_trailing_comma,
            return_type,
        } => syntax::TypeSyntax::Proc {
            span: *span,
            params: params
                .iter()
                .map(|param| syntax::ParamSyntax {
                    mutable: param.mutable,
                    name: param.name.clone(),
                    name_span: param.name_span,
                    ty: instantiate_type_syntax(&param.ty, frame),
                })
                .collect(),
            params_trailing_comma: *params_trailing_comma,
            return_type: return_type
                .as_ref()
                .map(|ty| Box::new(instantiate_type_syntax(ty, frame))),
        },
    }
}

fn instantiate_expr_syntax(expr: &syntax::ExprSyntax, frame: &ComptimeFrame) -> syntax::ExprSyntax {
    match expr {
        syntax::ExprSyntax::Name(name) => frame
            .locals
            .get(&name.name)
            .and_then(comptime_value_to_expr_syntax)
            .unwrap_or_else(|| syntax::ExprSyntax::Name(name.clone())),
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_) => expr.clone(),
        syntax::ExprSyntax::StructType(members, span) => syntax::ExprSyntax::StructType(
            members
                .iter()
                .map(|member| match member {
                    syntax::StructMemberSyntax::Field(field) => {
                        syntax::StructMemberSyntax::Field(syntax::FieldSyntax {
                            name: field.name.clone(),
                            name_span: field.name_span,
                            mutable: field.mutable,
                            ty: instantiate_type_syntax(&field.ty, frame),
                        })
                    }
                    syntax::StructMemberSyntax::Item(item) => {
                        syntax::StructMemberSyntax::Item(item.clone())
                    }
                })
                .collect(),
            *span,
        ),
        syntax::ExprSyntax::StructValue(ty, fields, span) => syntax::ExprSyntax::StructValue(
            instantiate_type_syntax(ty, frame),
            fields
                .iter()
                .map(|field| syntax::StructValueFieldSyntax {
                    name: field.name.clone(),
                    name_span: field.name_span,
                    value: instantiate_expr_syntax(&field.value, frame),
                })
                .collect(),
            *span,
        ),
        syntax::ExprSyntax::ArrayValue(values, span) => syntax::ExprSyntax::ArrayValue(
            values
                .iter()
                .map(|value| instantiate_expr_syntax(value, frame))
                .collect(),
            *span,
        ),
        syntax::ExprSyntax::Type(ty) => {
            syntax::ExprSyntax::Type(instantiate_type_syntax(ty, frame))
        }
        syntax::ExprSyntax::AddressOf(inner, span) => {
            syntax::ExprSyntax::AddressOf(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Deref(inner, span) => {
            syntax::ExprSyntax::Deref(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Field(base, field) => syntax::ExprSyntax::Field(
            Box::new(instantiate_expr_syntax(base, frame)),
            field.clone(),
        ),
        syntax::ExprSyntax::Index(base, index, span) => syntax::ExprSyntax::Index(
            Box::new(instantiate_expr_syntax(base, frame)),
            Box::new(instantiate_expr_syntax(index, frame)),
            *span,
        ),
        syntax::ExprSyntax::SliceRange {
            base,
            start,
            end,
            span,
        } => syntax::ExprSyntax::SliceRange {
            base: Box::new(instantiate_expr_syntax(base, frame)),
            start: Box::new(instantiate_expr_syntax(start, frame)),
            end: end
                .as_ref()
                .map(|end| Box::new(instantiate_expr_syntax(end, frame))),
            span: *span,
        },
        syntax::ExprSyntax::TagValue(callee, value, span) => syntax::ExprSyntax::TagValue(
            Box::new(instantiate_expr_syntax(callee, frame)),
            value
                .as_ref()
                .map(|value| Box::new(instantiate_expr_syntax(value, frame))),
            *span,
        ),
        syntax::ExprSyntax::Call(callee, args) => syntax::ExprSyntax::Call(
            Box::new(instantiate_expr_syntax(callee, frame)),
            args.iter()
                .map(|arg| instantiate_expr_syntax(arg, frame))
                .collect(),
        ),
        syntax::ExprSyntax::Not(inner, span) => {
            syntax::ExprSyntax::Not(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Try(inner, span) => {
            syntax::ExprSyntax::Try(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::OrElse(lhs, rhs, span) => syntax::ExprSyntax::OrElse(
            Box::new(instantiate_expr_syntax(lhs, frame)),
            Box::new(instantiate_expr_syntax(rhs, frame)),
            *span,
        ),
        syntax::ExprSyntax::Catch {
            expr,
            binding,
            block,
            span,
        } => syntax::ExprSyntax::Catch {
            expr: Box::new(instantiate_expr_syntax(expr, frame)),
            binding: binding.clone(),
            block: instantiate_block_syntax(block, frame),
            span: *span,
        },
        syntax::ExprSyntax::Neg(inner, span) => {
            syntax::ExprSyntax::Neg(Box::new(instantiate_expr_syntax(inner, frame)), *span)
        }
        syntax::ExprSyntax::Binary(lhs, op, rhs, span) => syntax::ExprSyntax::Binary(
            Box::new(instantiate_expr_syntax(lhs, frame)),
            *op,
            Box::new(instantiate_expr_syntax(rhs, frame)),
            *span,
        ),
    }
}

fn comptime_value_to_expr_syntax(value: &ComptimeValue) -> Option<syntax::ExprSyntax> {
    match value {
        ComptimeValue::Allocator(allocator) => {
            Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
                name: allocator.display().trim_start_matches('.').to_string(),
                span: Span::new(0, 0),
            }))
        }
        ComptimeValue::Enum(value) => {
            Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
                name: value.clone(),
                span: Span::new(0, 0),
            }))
        }
        ComptimeValue::TargetKind(value) => {
            Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
                name: value.display().trim_start_matches('.').to_string(),
                span: Span::new(0, 0),
            }))
        }
        ComptimeValue::TargetArch(value) => {
            Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
                name: value.display().trim_start_matches('.').to_string(),
                span: Span::new(0, 0),
            }))
        }
        ComptimeValue::TargetOs(value) => {
            Some(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
                name: value.display().trim_start_matches('.').to_string(),
                span: Span::new(0, 0),
            }))
        }
        ComptimeValue::Int(value) => Some(syntax::ExprSyntax::Int(*value, Span::new(0, 0))),
        ComptimeValue::Bool(value) => Some(syntax::ExprSyntax::Bool(*value, Span::new(0, 0))),
        ComptimeValue::String(value) => {
            Some(syntax::ExprSyntax::String(value.clone(), Span::new(0, 0)))
        }
        ComptimeValue::Type(_) => {
            comptime_value_to_type_syntax(value).and_then(type_syntax_to_expr_syntax)
        }
        ComptimeValue::Target(_)
        | ComptimeValue::Link(_)
        | ComptimeValue::LinkSet(_)
        | ComptimeValue::StructLiteral { .. } => None,
    }
}

fn comptime_value_to_type_syntax(value: &ComptimeValue) -> Option<syntax::TypeSyntax> {
    match value {
        ComptimeValue::Type(ty) => type_syntax_from_semantic_type(ty),
        _ => None,
    }
}

fn type_syntax_to_expr_syntax(ty: syntax::TypeSyntax) -> Option<syntax::ExprSyntax> {
    match ty {
        syntax::TypeSyntax::Named { name, span } => {
            Some(syntax::ExprSyntax::Name(syntax::NameExprSyntax { name, span }))
        }
        syntax::TypeSyntax::Path { segments, .. } => {
            let mut segments = segments.into_iter();
            let first = segments.next()?;
            let mut expr = syntax::ExprSyntax::Name(first);
            for segment in segments {
                expr = syntax::ExprSyntax::Field(Box::new(expr), segment);
            }
            Some(expr)
        }
        syntax::TypeSyntax::Call {
            callee,
            args,
            span: _,
            ..
        } => {
            let callee = type_syntax_to_expr_syntax(syntax::TypeSyntax::Path {
                segments: callee,
                span: Span::new(0, 0),
            })?;
            Some(syntax::ExprSyntax::Call(Box::new(callee), args))
        }
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => {
            Some(syntax::ExprSyntax::Call(
                Box::new(syntax::ExprSyntax::Builtin(builtin)),
                args,
            ))
        }
        syntax::TypeSyntax::Slice { .. }
        | syntax::TypeSyntax::UnknownArray { .. }
        | syntax::TypeSyntax::FixedArray { .. }
        | syntax::TypeSyntax::Option { .. }
        | syntax::TypeSyntax::Pointer { .. }
        | syntax::TypeSyntax::ErrorUnion { .. }
        | syntax::TypeSyntax::Proc { .. } => None,
    }
}

fn type_syntax_from_comptime_value(value: &ComptimeValue) -> Option<syntax::TypeSyntax> {
    match value {
        ComptimeValue::Type(ty) => type_syntax_from_semantic_type(ty),
        _ => None,
    }
}

fn comptime_arg_display_in_frame(
    expr: &ComptimeExprIr,
    value: &ComptimeValue,
    frame: &ComptimeFrame,
) -> String {
    type_syntax_from_comptime_value(value)
        .or_else(|| type_syntax_from_comptime_expr_in_frame(expr, frame))
        .map(|ty| format_type_arg_syntax(&ty))
        .unwrap_or_else(|| display_comptime_value(value))
}

fn type_syntax_from_comptime_expr_in_frame(
    expr: &ComptimeExprIr,
    frame: &ComptimeFrame,
) -> Option<syntax::TypeSyntax> {
    match expr {
        ComptimeExprIr::Name(name) => frame.local_type_syntaxes.get(name).cloned(),
        _ => None,
    }
}

fn type_syntax_from_comptime_arg_syntax(expr: &syntax::ExprSyntax) -> Option<syntax::TypeSyntax> {
    match expr {
        syntax::ExprSyntax::Type(ty) => Some(ty.clone()),
        syntax::ExprSyntax::Name(name) => Some(syntax::TypeSyntax::Named {
            name: name.name.clone(),
            span: name.span,
        }),
        syntax::ExprSyntax::Field(_, _) => {
            let segments = expr_type_path_segments(expr)?;
            Some(syntax::TypeSyntax::Path {
                span: syntax_expr_span(expr),
                segments,
            })
        }
        _ => None,
    }
}

fn format_type_arg_syntax(ty: &syntax::TypeSyntax) -> String {
    match ty {
        syntax::TypeSyntax::Named { name, .. } => name.clone(),
        syntax::TypeSyntax::Path { segments, .. } => segments
            .iter()
            .map(|segment| segment.name.as_str())
            .collect::<Vec<_>>()
            .join("."),
        syntax::TypeSyntax::Call { callee, args, .. } => format!(
            "{}({})",
            callee
                .iter()
                .map(|segment| segment.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::TypeSyntax::BuiltinCall { builtin, args, .. } => format!(
            "@{}({})",
            builtin.name,
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => format!("{ty:?}"),
    }
}

fn expr_type_path_segments(expr: &syntax::ExprSyntax) -> Option<Vec<syntax::NameExprSyntax>> {
    match expr {
        syntax::ExprSyntax::Name(name) => Some(vec![name.clone()]),
        syntax::ExprSyntax::Field(base, field) => {
            let mut segments = expr_type_path_segments(base)?;
            segments.push(field.clone());
            Some(segments)
        }
        _ => None,
    }
}

fn type_syntax_from_semantic_type(ty: &Type) -> Option<syntax::TypeSyntax> {
    let span = Span::new(0, 0);
    match ty {
        Type::Type => Some(syntax::TypeSyntax::Named {
            name: "type".to_string(),
            span,
        }),
        Type::Allocator => Some(syntax::TypeSyntax::Named {
            name: "Allocator".to_string(),
            span,
        }),
        Type::Gc => Some(syntax::TypeSyntax::Named {
            name: "GC".to_string(),
            span,
        }),
        Type::Abi => Some(syntax::TypeSyntax::Named {
            name: "Abi".to_string(),
            span,
        }),
        Type::Target => Some(syntax::TypeSyntax::Named {
            name: "Target".to_string(),
            span,
        }),
        Type::TargetKind => Some(syntax::TypeSyntax::Named {
            name: "TargetKind".to_string(),
            span,
        }),
        Type::TargetArch => Some(syntax::TypeSyntax::Named {
            name: "TargetArch".to_string(),
            span,
        }),
        Type::TargetOs => Some(syntax::TypeSyntax::Named {
            name: "TargetOs".to_string(),
            span,
        }),
        Type::Link => Some(syntax::TypeSyntax::Named {
            name: "Link".to_string(),
            span,
        }),
        Type::LinkSet => Some(syntax::TypeSyntax::Named {
            name: "LinkSet".to_string(),
            span,
        }),
        Type::Bool => Some(syntax::TypeSyntax::Named {
            name: "bool".to_string(),
            span,
        }),
        Type::I8 => Some(syntax::TypeSyntax::Named {
            name: "i8".to_string(),
            span,
        }),
        Type::I16 => Some(syntax::TypeSyntax::Named {
            name: "i16".to_string(),
            span,
        }),
        Type::I32 => Some(syntax::TypeSyntax::Named {
            name: "i32".to_string(),
            span,
        }),
        Type::I64 => Some(syntax::TypeSyntax::Named {
            name: "i64".to_string(),
            span,
        }),
        Type::U8 => Some(syntax::TypeSyntax::Named {
            name: "u8".to_string(),
            span,
        }),
        Type::U16 => Some(syntax::TypeSyntax::Named {
            name: "u16".to_string(),
            span,
        }),
        Type::U32 => Some(syntax::TypeSyntax::Named {
            name: "u32".to_string(),
            span,
        }),
        Type::U64 => Some(syntax::TypeSyntax::Named {
            name: "u64".to_string(),
            span,
        }),
        Type::F32 => Some(syntax::TypeSyntax::Named {
            name: "f32".to_string(),
            span,
        }),
        Type::F64 => Some(syntax::TypeSyntax::Named {
            name: "f64".to_string(),
            span,
        }),
        Type::String => Some(syntax::TypeSyntax::Named {
            name: "string".to_string(),
            span,
        }),
        Type::Unit => Some(syntax::TypeSyntax::Named {
            name: "void".to_string(),
            span,
        }),
        Type::Slice {
            element,
            allocator: Some(allocator),
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::Slice {
            span,
            allocator: Some(Box::new(syntax::ExprSyntax::InferredMember(
                syntax::NameExprSyntax {
                    name: allocator.display().trim_start_matches('.').to_string(),
                    span,
                },
            ))),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element)?),
        }),
        Type::Slice {
            element,
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::Slice {
            span,
            allocator: None,
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element)?),
        }),
        Type::UnknownArray {
            element,
            allocator: Some(allocator),
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::UnknownArray {
            span,
            allocator: Some(Box::new(syntax::ExprSyntax::InferredMember(
                syntax::NameExprSyntax {
                    name: allocator.display().trim_start_matches('.').to_string(),
                    span,
                },
            ))),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element)?),
        }),
        Type::UnknownArray {
            element,
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::UnknownArray {
            span,
            allocator: None,
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element)?),
        }),
        Type::FixedArray { element, len } => Some(syntax::TypeSyntax::FixedArray {
            span,
            len: *len,
            element: Box::new(type_syntax_from_semantic_type(element)?),
        }),
        Type::Option(inner) => Some(syntax::TypeSyntax::Option {
            span,
            inner: Box::new(type_syntax_from_semantic_type(inner)?),
        }),
        Type::ErrorUnion { error, payload } => Some(syntax::TypeSyntax::ErrorUnion {
            span,
            error: Box::new(type_syntax_from_semantic_type(error)?),
            payload: Box::new(type_syntax_from_semantic_type(payload)?),
        }),
        Type::Pointer {
            pointee,
            allocator: Some(allocator),
            ..
        } => Some(syntax::TypeSyntax::Pointer {
            span,
            allocator: Some(Box::new(syntax::ExprSyntax::InferredMember(
                syntax::NameExprSyntax {
                    name: allocator.display().trim_start_matches('.').to_string(),
                    span,
                },
            ))),
            mutable: true,
            pointee: Box::new(type_syntax_from_semantic_type(pointee)?),
        }),
        Type::Pointer {
            pointee, mutable, ..
        } => Some(syntax::TypeSyntax::Pointer {
            span,
            allocator: None,
            mutable: *mutable,
            pointee: Box::new(type_syntax_from_semantic_type(pointee)?),
        }),
        Type::Proc {
            params,
            return_type,
        } => Some(syntax::TypeSyntax::Proc {
            span,
            params: params
                .iter()
                .map(|param| syntax::ParamSyntax {
                    mutable: false,
                    name: param.name.clone(),
                    name_span: span,
                    ty: type_syntax_from_semantic_type(&param.ty).unwrap_or(
                        syntax::TypeSyntax::Named {
                            name: "_".to_string(),
                            span,
                        },
                    ),
                })
                .collect(),
            params_trailing_comma: false,
            return_type: Some(Box::new(type_syntax_from_semantic_type(return_type)?)),
        }),
        Type::Aggregate(aggregate) => Some(type_syntax_from_aggregate_name(&aggregate.name, span)),
        Type::Module(_) | Type::ConstInt | Type::ConstFloat | Type::Unknown => None,
    }
}

fn type_syntax_from_aggregate_name(name: &str, span: Span) -> syntax::TypeSyntax {
    if name.contains('(') {
        return syntax::TypeSyntax::Named {
            name: name.to_string(),
            span,
        };
    }
    let segments = name
        .split('.')
        .map(|name| syntax::NameExprSyntax {
            name: name.to_string(),
            span,
        })
        .collect::<Vec<_>>();
    if segments.len() == 1 {
        syntax::TypeSyntax::Named {
            name: name.to_string(),
            span,
        }
    } else {
        syntax::TypeSyntax::Path { segments, span }
    }
}

fn proc_syntax_from_head(proc: &syntax::ProcSyntax, head: &ProcHead) -> syntax::ProcSyntax {
    let span = Span::new(0, 0);
    let mut proc = proc.clone();
    for (param, head_param) in proc.params.iter_mut().zip(&head.params) {
        if let Some(ty) = type_syntax_from_semantic_type(&head_param.binding.ty) {
            param.ty = ty;
        }
    }
    proc.return_type = match type_syntax_from_semantic_type(&head.return_type) {
        Some(ty) => Some(ty),
        None if head.return_type == Type::Unit => Some(syntax::TypeSyntax::Named {
            name: "void".to_string(),
            span,
        }),
        None => proc.return_type,
    };
    proc
}

impl<'a, 'b> ComptimeVm<'a, 'b> {
    fn new(
        module_envs: &'a HashMap<ModuleKey, ComptimeModuleEnv<'a>>,
        target: Option<Target>,
        seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
        next_decl_id: &'b mut u32,
        next_container_id: &'b mut u32,
        diagnostics: &'b mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            module_envs,
            target,
            seen_instantiations,
            next_decl_id,
            next_container_id,
            diagnostics,
        }
    }

    fn execute_call(&mut self, call: &ComptimeCall<'a>) -> Option<ComptimeVmResult> {
        if call.proc_head.params.len() != call.args.len()
            || !call
                .proc_head
                .params
                .iter()
                .all(|param| param.mode == ParamMode::Comptime)
        {
            return None;
        }

        let body = lower_comptime_body(&call.proc_syntax.body)?;

        let mut frame = ComptimeFrame {
            proc_head: call.proc_head.clone(),
            scope_module: call.proc_head.canonical_path.module.clone(),
            scope_container_id: call.proc_head.container_id,
            locals: call
                .proc_head
                .params
                .iter()
                .zip(call.args.iter())
                .map(|(param, arg)| (param.binding.name.clone(), arg.clone()))
                .collect(),
            local_type_syntaxes: call
                .proc_head
                .params
                .iter()
                .zip(call.arg_type_syntaxes.iter())
                .filter_map(|(param, ty)| Some((param.binding.name.clone(), ty.clone()?)))
                .collect(),
            arg_displays: call.arg_displays.clone(),
            call_span: call.call_span,
        };
        let mut effects = Vec::new();
        let result = self.execute_block(&body, &mut frame, &mut effects);

        Some(ComptimeVmResult {
            value: result?,
            effects,
        })
    }

    fn execute_block(
        &mut self,
        statements: &[ComptimeStmtIr],
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        for statement in statements {
            match statement {
                ComptimeStmtIr::Bind { name, value } => {
                    let value = self.eval_expr(value, frame, effects)?;
                    let value = match value {
                        ComptimeValue::StructLiteral {
                            fields,
                            items,
                            span,
                        } => self.instantiate_struct_literal(
                            self.local_struct_display(frame, name),
                            fields,
                            items,
                            frame,
                            span,
                            frame
                                .proc_head
                                .canonical_path
                                .child(name)
                                .with_instantiation(frame.arg_displays.join(",")),
                            self.call_provenance(frame),
                            effects,
                        ),
                        other => other,
                    };
                    frame.locals.insert(name.clone(), value);
                }
                ComptimeStmtIr::Expr(expr) => {
                    let _ = self.eval_expr(expr, frame, effects)?;
                }
                ComptimeStmtIr::Match { span, value, arms } => {
                    let matched = self.eval_expr(value, frame, effects)?;
                    let mut matched_arm = false;
                    for arm in arms {
                        if self.match_pattern(&matched, &arm.pattern) {
                            matched_arm = true;
                            let mut arm_frame = frame.clone();
                            if let Some(result) =
                                self.execute_block(&arm.block, &mut arm_frame, effects)
                            {
                                return Some(result);
                            }
                            break;
                        }
                    }
                    if !matched_arm {
                        self.diagnostics.push(Diagnostic::error(
                            "comptime match did not match any arm",
                            Some(*span),
                        ));
                        return None;
                    }
                }
                ComptimeStmtIr::Return(expr) => {
                    return self.eval_expr(expr, frame, effects);
                }
            }
        }

        None
    }

    fn collect_link_directives(
        &mut self,
        expr: &syntax::ExprSyntax,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Vec<LinkDirective>> {
        let syntax::ExprSyntax::Call(callee, args) = expr else {
            return None;
        };
        let syntax::ExprSyntax::Builtin(name) = callee.as_ref() else {
            return None;
        };
        if name.name == "linkSystemLibrary" {
            self.diagnostics.push(Diagnostic::error(
                "`@linkSystemLibrary` is not valid YSA; use `@link(@systemLibrary(\"name\"))`",
                Some(name.span),
            ));
            return None;
        }
        if name.name != "link" {
            return None;
        }
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "@link expects a single comptime `Link` or `LinkSet` value",
                Some(syntax_expr_span(expr)),
            ));
            return None;
        }

        let Some(link_expr) = lower_comptime_expr(&args[0]) else {
            self.diagnostics.push(Diagnostic::error(
                "@link expects a comptime expression that the VM can evaluate",
                Some(syntax_expr_span(&args[0])),
            ));
            return None;
        };

        match self.eval_expr(&link_expr, frame, effects)? {
            ComptimeValue::Link(link) => Some(vec![link]),
            ComptimeValue::LinkSet(links) => Some(links),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "@link expects a comptime `Link` or `LinkSet` result",
                    Some(syntax_expr_span(&args[0])),
                ));
                None
            }
        }
    }

    fn eval_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match expr {
            ComptimeExprIr::Int(value) => Some(ComptimeValue::Int(*value)),
            ComptimeExprIr::Bool(value) => Some(ComptimeValue::Bool(*value)),
            ComptimeExprIr::String(value) => Some(ComptimeValue::String(value.clone())),
            ComptimeExprIr::Name(name) => self.resolve_name_in_frame(name, frame),
            ComptimeExprIr::Field(base, field, span) => {
                let base = self.eval_expr(base, frame, effects)?;
                match base {
                    ComptimeValue::Target(target) => match field.as_str() {
                        "kind" => Some(ComptimeValue::TargetKind(target_kind_value(target.kind()))),
                        "arch" => Some(ComptimeValue::TargetArch(target_arch_value(target.arch))),
                        "os" => Some(ComptimeValue::TargetOs(target_os_value(target.os))),
                        "triple" => Some(ComptimeValue::String(match target.kind() {
                            TargetKind::Native => target.llvm_triple().to_string(),
                            TargetKind::JavaScript => "javascript".to_string(),
                        })),
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "@target() has no field `{field}`; expected `kind`, `arch`, `os`, or `triple`"
                                ),
                                Some(*span),
                            ));
                            None
                        }
                    },
                    ComptimeValue::Type(Type::Module(path)) => {
                        self.resolve_module_member_value(&path, field, *span)
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "comptime field access is only supported on `@target()` or module values",
                            Some(*span),
                        ));
                        None
                    }
                }
            }
            ComptimeExprIr::StructType { members, span } => {
                let mut fields = Vec::new();
                let mut items = Vec::new();
                for member in members {
                    match member {
                        ComptimeStructMemberIr::Field(field) => fields.push(FieldDecl {
                            name: field.name.clone(),
                            definition_span: field.definition_span,
                            mutable: field.mutable,
                            ty: self.lower_type_in_frame(&field.ty, frame, effects)?,
                        }),
                        ComptimeStructMemberIr::Item(item) => items.push(item.clone()),
                    }
                }
                Some(ComptimeValue::StructLiteral {
                    fields,
                    items,
                    span: *span,
                })
            }
            ComptimeExprIr::BuiltinCall {
                builtin,
                args,
                span,
            } => self.eval_builtin_call(builtin, args, *span, frame, effects),
            ComptimeExprIr::Call { callee, args, span } => {
                let target = resolve_comptime_proc(
                    self.module_envs,
                    &frame.scope_module,
                    frame.scope_container_id,
                    callee,
                )?;
                let call_args = args
                    .iter()
                    .map(|arg| self.eval_expr(arg, frame, effects))
                    .collect::<Option<Vec<_>>>()?;
                let arg_displays = call_args
                    .iter()
                    .map(display_comptime_value)
                    .collect::<Vec<_>>();
                let arg_type_syntaxes = call_args
                    .iter()
                    .map(type_syntax_from_comptime_value)
                    .collect();
                let call = ComptimeCall {
                    declared: target.declared,
                    proc_syntax: target.proc_syntax,
                    proc_head: target.proc_head,
                    caller_module_key: frame.scope_module.clone(),
                    args: call_args,
                    arg_type_syntaxes,
                    arg_displays,
                    call_span: *span,
                };
                let mut eval_result = self.execute_call(&call)?;
                effects.append(&mut eval_result.effects);
                let display = comptime_instantiation_display(call.proc_head, &call.arg_displays);
                match eval_result.value {
                    ComptimeValue::StructLiteral {
                        fields,
                        items,
                        span,
                    } => Some(self.instantiate_struct_literal(
                        display,
                        fields,
                        items,
                        frame,
                        span,
                        CanonicalPath {
                            module: call.caller_module_key.clone(),
                            segments: call.proc_head.canonical_path.segments.clone(),
                            instantiation: Some(call.arg_displays.join(",")),
                        },
                        self.call_provenance_from_call(&call),
                        effects,
                    )),
                    other => Some(other),
                }
            }
            ComptimeExprIr::CompareEq(lhs, rhs) => {
                let lhs = self.eval_expr(lhs, frame, effects)?;
                let rhs = self.eval_expr(rhs, frame, effects)?;
                self.compare_eq(lhs, rhs, frame.call_span)
            }
            ComptimeExprIr::Neg(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Int(value) => Some(ComptimeValue::Int(-value)),
                _ => None,
            },
            ComptimeExprIr::Not(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Bool(value) => Some(ComptimeValue::Bool(!value)),
                _ => None,
            },
        }
    }

    fn eval_builtin_call(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match builtin {
            "target" => {
                if !args.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "@target expects no arguments",
                        Some(span),
                    ));
                    return None;
                }
                match self.target {
                    Some(target) => Some(ComptimeValue::Target(target)),
                    None => {
                        self.diagnostics.push(Diagnostic::error(
                            "@target is only available when the compiler has an explicit build target",
                            Some(span),
                        ));
                        None
                    }
                }
            }
            "compileError" => {
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "@compileError expects one string argument",
                        Some(span),
                    ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let message = self.expect_string_value(
                    resolved,
                    span,
                    "@compileError expects a string argument",
                )?;
                self.diagnostics.push(Diagnostic::error(
                    format!("@compileError: {message}"),
                    Some(span),
                ));
                None
            }
            "systemLibrary" => {
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "@systemLibrary expects one string argument",
                        Some(span),
                    ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let name = self.expect_string_value(
                    resolved,
                    span,
                    "@systemLibrary expects a string argument",
                )?;
                Some(ComptimeValue::Link(LinkDirective {
                    span,
                    kind: LinkDirectiveKind::SystemLibrary,
                    name,
                }))
            }
            "jsModule" => {
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "@jsModule expects one string argument",
                        Some(span),
                    ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let name = self.expect_string_value(
                    resolved,
                    span,
                    "@jsModule expects a string argument",
                )?;
                Some(ComptimeValue::Link(LinkDirective {
                    span,
                    kind: LinkDirectiveKind::JsModule,
                    name,
                }))
            }
            "linkSet" => {
                let mut links = Vec::new();
                for arg in args {
                    match self.eval_expr(arg, frame, effects)? {
                        ComptimeValue::Link(link) => links.push(link),
                        ComptimeValue::LinkSet(nested) => links.extend(nested),
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "@linkSet expects `Link` or `LinkSet` arguments",
                                Some(span),
                            ));
                            return None;
                        }
                    }
                }
                Some(ComptimeValue::LinkSet(links))
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    format!("unknown comptime builtin `@{builtin}`"),
                    Some(span),
                ));
                None
            }
        }
    }

    fn resolve_name_in_frame(
        &mut self,
        name: &str,
        frame: &ComptimeFrame,
    ) -> Option<ComptimeValue> {
        if let Some(value) = frame.locals.get(name) {
            return Some(value.clone());
        }

        let declared = call_declared_module(frame, self.module_envs);
        let env = self.module_envs.get(&declared.module_key)?;
        if let Some(member) = env
            .decl_table
            .resolve_in_scope(frame.scope_container_id, name)
        {
            if let Some(value) = member
                .const_value
                .as_ref()
                .and_then(comptime_value_from_semantic_value)
            {
                return Some(value);
            }
            if let Type::Aggregate(aggregate) = &member.ty {
                return Some(ComptimeValue::Type(Type::Aggregate(aggregate.clone())));
            }
        }

        resolve_named_comptime_value(name, declared)
    }

    fn resolve_module_member_value(
        &mut self,
        path: &CanonicalPath,
        field: &str,
        span: Span,
    ) -> Option<ComptimeValue> {
        let Some(env) = self.module_envs.get(&path.module) else {
            self.diagnostics.push(Diagnostic::error(
                format!("unknown module `{}`", path.module.display()),
                Some(span),
            ));
            return None;
        };
        let Some(member) = env.decl_table.resolve_member(ContainerId(0), field) else {
            self.diagnostics.push(Diagnostic::error(
                format!("module `{}` has no member `{field}`", path.module.display()),
                Some(span),
            ));
            return None;
        };
        if let Some(value) = member
            .const_value
            .as_ref()
            .and_then(comptime_value_from_semantic_value)
        {
            return Some(value);
        }
        if let Type::Aggregate(aggregate) = &member.ty {
            return Some(ComptimeValue::Type(Type::Aggregate(aggregate.clone())));
        }
        None
    }

    fn expect_string_value(
        &mut self,
        value: ComptimeValue,
        span: Span,
        message: &str,
    ) -> Option<String> {
        match value {
            ComptimeValue::String(value) | ComptimeValue::Enum(value) => Some(value),
            ComptimeValue::TargetKind(value) => {
                Some(value.display().trim_start_matches('.').to_string())
            }
            ComptimeValue::TargetArch(value) => {
                Some(value.display().trim_start_matches('.').to_string())
            }
            ComptimeValue::TargetOs(value) => {
                Some(value.display().trim_start_matches('.').to_string())
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::error(message, Some(span)));
                None
            }
        }
    }

    fn compare_eq(
        &mut self,
        lhs: ComptimeValue,
        rhs: ComptimeValue,
        span: Span,
    ) -> Option<ComptimeValue> {
        let result = match (&lhs, &rhs) {
            (ComptimeValue::Int(lhs), ComptimeValue::Int(rhs)) => Some(lhs == rhs),
            (ComptimeValue::Bool(lhs), ComptimeValue::Bool(rhs)) => Some(lhs == rhs),
            (ComptimeValue::String(lhs), ComptimeValue::String(rhs)) => Some(lhs == rhs),
            (ComptimeValue::Enum(lhs), ComptimeValue::Enum(rhs)) => Some(lhs == rhs),
            _ => match (comptime_tag_name(&lhs), comptime_tag_name(&rhs)) {
                (Some(lhs), Some(rhs)) => Some(lhs == rhs),
                _ => None,
            },
        };

        match result {
            Some(value) => Some(ComptimeValue::Bool(value)),
            None => {
                self.diagnostics.push(Diagnostic::error(
                    "comptime equality comparisons require matching comptime values",
                    Some(span),
                ));
                None
            }
        }
    }

    fn match_pattern(
        &mut self,
        value: &ComptimeValue,
        pattern: &syntax::MatchPatternSyntax,
    ) -> bool {
        match pattern {
            syntax::MatchPatternSyntax::Wildcard(_) => true,
            syntax::MatchPatternSyntax::Int(expected, _) => {
                matches!(value, ComptimeValue::Int(actual) if actual == expected)
            }
            syntax::MatchPatternSyntax::Bool(expected, _) => {
                matches!(value, ComptimeValue::Bool(actual) if actual == expected)
            }
            syntax::MatchPatternSyntax::String(expected, _) => {
                matches!(value, ComptimeValue::String(actual) if actual == expected)
            }
            syntax::MatchPatternSyntax::TagVariant {
                name,
                binding,
                span,
            } => {
                if binding.is_some() {
                    self.diagnostics.push(Diagnostic::error(
                        "comptime matches do not support payload captures",
                        Some(*span),
                    ));
                    return false;
                }
                comptime_tag_name(value).is_some_and(|actual| actual == name)
            }
            syntax::MatchPatternSyntax::OptionNone(span)
            | syntax::MatchPatternSyntax::OptionSome { span, .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "comptime matches currently support only `_`, integers, booleans, strings, and enum-like `.<name>` patterns",
                    Some(*span),
                ));
                false
            }
        }
    }

    fn lower_type_in_frame(
        &mut self,
        ty: &ComptimeTypeIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        match ty {
            ComptimeTypeIr::Named(name) if frame.locals.contains_key(name) => {
                match frame.locals.get(name)? {
                    ComptimeValue::Type(ty) => Some(ty.clone()),
                    ComptimeValue::StructLiteral { .. } => {
                        Some(Type::Aggregate(AggregateType::unresolved(name.clone())))
                    }
                    ComptimeValue::Target(_)
                    | ComptimeValue::Enum(_)
                    | ComptimeValue::Allocator(_)
                    | ComptimeValue::TargetKind(_)
                    | ComptimeValue::TargetArch(_)
                    | ComptimeValue::TargetOs(_)
                    | ComptimeValue::Link(_)
                    | ComptimeValue::LinkSet(_)
                    | ComptimeValue::Int(_)
                    | ComptimeValue::Bool(_)
                    | ComptimeValue::String(_) => None,
                }
            }
            ComptimeTypeIr::Call { callee, args, span } => {
                let Some(target) = resolve_comptime_proc(
                    self.module_envs,
                    &frame.scope_module,
                    frame.scope_container_id,
                    callee,
                ) else {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown comptime proc `{}`", callee.join(".")),
                        Some(*span),
                    ));
                    return None;
                };
                let resolved_args = args
                    .iter()
                    .map(|arg| self.eval_expr(arg, frame, effects))
                    .collect::<Option<Vec<_>>>()?;
                let arg_displays = args
                    .iter()
                    .zip(resolved_args.iter())
                    .map(|(arg, value)| comptime_arg_display_in_frame(arg, value, frame))
                    .collect::<Vec<_>>();
                let arg_type_syntaxes = args
                    .iter()
                    .zip(resolved_args.iter())
                    .map(|(arg, value)| {
                        type_syntax_from_comptime_value(value)
                            .or_else(|| type_syntax_from_comptime_expr_in_frame(arg, frame))
                    })
                    .collect();
                let call = ComptimeCall {
                    declared: target.declared,
                    proc_syntax: target.proc_syntax,
                    proc_head: target.proc_head,
                    caller_module_key: frame.scope_module.clone(),
                    args: resolved_args,
                    arg_type_syntaxes,
                    arg_displays,
                    call_span: *span,
                };
                let mut eval_result = self.execute_call(&call)?;
                effects.append(&mut eval_result.effects);
                let display = comptime_instantiation_display(call.proc_head, &call.arg_displays);
                match eval_result.value {
                    ComptimeValue::Type(ty) => Some(ty),
                    ComptimeValue::StructLiteral { .. } => {
                        Some(Type::Aggregate(AggregateType::unresolved(display)))
                    }
                    ComptimeValue::Target(_)
                    | ComptimeValue::Enum(_)
                    | ComptimeValue::Allocator(_)
                    | ComptimeValue::TargetKind(_)
                    | ComptimeValue::TargetArch(_)
                    | ComptimeValue::TargetOs(_)
                    | ComptimeValue::Link(_)
                    | ComptimeValue::LinkSet(_)
                    | ComptimeValue::Int(_)
                    | ComptimeValue::Bool(_)
                    | ComptimeValue::String(_) => None,
                }
            }
            ComptimeTypeIr::BuiltinCall {
                builtin,
                args,
                span,
            } => self.lower_builtin_type_in_frame(builtin, args, *span, frame, effects),
            ComptimeTypeIr::Slice {
                element,
                allocator,
                zero_terminated,
                mutable,
            } => {
                let allocator = allocator
                    .as_ref()
                    .and_then(|expr| self.eval_expr(expr, frame, effects))
                    .and_then(|value| match value {
                        ComptimeValue::Allocator(allocator) => Some(allocator),
                        _ => None,
                    });
                Some(Type::Slice {
                    element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                    zero_terminated: *zero_terminated,
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::UnknownArray {
                element,
                allocator,
                zero_terminated,
                mutable,
            } => {
                let allocator = allocator
                    .as_ref()
                    .and_then(|expr| self.eval_expr(expr, frame, effects))
                    .and_then(|value| match value {
                        ComptimeValue::Allocator(allocator) => Some(allocator),
                        _ => None,
                    });
                Some(Type::UnknownArray {
                    element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                    zero_terminated: *zero_terminated,
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::FixedArray { element, len } => Some(Type::FixedArray {
                element: Arc::new(self.lower_type_in_frame(element, frame, effects)?),
                len: *len,
            }),
            ComptimeTypeIr::Option(inner) => Some(Type::Option(Arc::new(
                self.lower_type_in_frame(inner, frame, effects)?,
            ))),
            ComptimeTypeIr::ErrorUnion(error, payload) => Some(Type::ErrorUnion {
                error: Arc::new(self.lower_type_in_frame(error, frame, effects)?),
                payload: Arc::new(self.lower_type_in_frame(payload, frame, effects)?),
            }),
            ComptimeTypeIr::Pointer {
                pointee,
                allocator,
                mutable,
            } => {
                let allocator = allocator
                    .as_ref()
                    .and_then(|expr| self.eval_expr(expr, frame, effects))
                    .and_then(|value| match value {
                        ComptimeValue::Allocator(allocator) => Some(allocator),
                        _ => None,
                    });
                Some(Type::Pointer {
                    pointee: Arc::new(self.lower_type_in_frame(pointee, frame, effects)?),
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::Named(name) => self
                .resolve_qualified_type_name_in_frame(name, frame)
                .or_else(|| self.resolve_name_in_frame(name, frame))
                .or_else(|| builtin_named_comptime_value(name))
                .and_then(|value| match value {
                    ComptimeValue::Type(ty) => Some(ty),
                    _ => None,
                })
                .or_else(|| Some(Type::Aggregate(AggregateType::unresolved(name.clone())))),
        }
    }

    fn resolve_qualified_type_name_in_frame(
        &mut self,
        name: &str,
        frame: &ComptimeFrame,
    ) -> Option<ComptimeValue> {
        let mut segments = name.split('.');
        let first = segments.next()?;
        let mut current = self.resolve_name_in_frame(first, frame)?;
        for segment in segments {
            current = match current {
                ComptimeValue::Type(Type::Module(path)) => {
                    self.resolve_module_member_value(&path, segment, frame.call_span)?
                }
                _ => return None,
            };
        }
        Some(current)
    }

    fn instantiate_struct_literal(
        &mut self,
        display: String,
        fields: Vec<FieldDecl>,
        items: Vec<syntax::ItemSyntax>,
        frame: &ComptimeFrame,
        span: Span,
        canonical_path: CanonicalPath,
        provenance: Provenance,
        effects: &mut Vec<VmEffect>,
    ) -> ComptimeValue {
        let declared = self
            .module_envs
            .get(&canonical_path.module)
            .map(|env| env.declared)
            .unwrap_or_else(|| {
                panic!(
                    "missing comptime module env for `{}`",
                    canonical_path.module.display()
                )
            });
        if !self.seen_instantiations.contains_key(&display) {
            let decl_id = DeclId(*self.next_decl_id);
            *self.next_decl_id += 1;
            let container_id = ContainerId(*self.next_container_id);
            *self.next_container_id += 1;
            self.seen_instantiations
                .insert(display.clone(), (decl_id, container_id));
            effects.push(VmEffect::Register(RegistrationRequest::Struct {
                head: StructDecl {
                    decl_id,
                    container_id,
                    parent_container_id: declared.root_container,
                    canonical_path: canonical_path.clone(),
                    name: display.clone(),
                    kind: AggregateKind::Struct,
                    definition_span: span,
                    note: None,
                    fields,
                },
                container: Container {
                    container_id,
                    kind: ContainerKind::Struct,
                    name: Some(display.clone()),
                    decl_id: Some(decl_id),
                    parent_container_id: Some(declared.root_container),
                    canonical_path: canonical_path.clone(),
                    members: Vec::new(),
                },
                provenance: provenance.clone(),
            }));
            let this_ty = Type::Aggregate(AggregateType {
                decl_id,
                module_key: Some(canonical_path.module.clone()),
                name: display.clone(),
            });
            self.register_generated_members(
                &items,
                frame,
                &canonical_path,
                container_id,
                &this_ty,
                &provenance,
                effects,
            );
        }
        let (decl_id, _) = self
            .seen_instantiations
            .get(&display)
            .copied()
            .expect("generated struct instantiation recorded");
        ComptimeValue::Type(Type::Aggregate(AggregateType {
            decl_id,
            module_key: Some(canonical_path.module),
            name: display,
        }))
    }

    fn register_generated_members(
        &mut self,
        items: &[syntax::ItemSyntax],
        frame: &ComptimeFrame,
        parent_path: &CanonicalPath,
        parent_container_id: ContainerId,
        this_ty: &Type,
        provenance: &Provenance,
        effects: &mut Vec<VmEffect>,
    ) {
        for item in items {
            match item {
                syntax::ItemSyntax::Directive(_) => {}
                syntax::ItemSyntax::Proc(proc) => {
                    let proc = instantiate_proc_syntax(proc, frame);
                    let decl_id = DeclId(*self.next_decl_id);
                    *self.next_decl_id += 1;
                    let params = proc
                        .params
                        .iter()
                        .map(|param| {
                            let mut ty = lower_comptime_type(&param.ty)
                                .and_then(|ty| self.lower_type_in_frame(&ty, frame, effects))
                                .unwrap_or_else(|| lower_type(&param.ty));
                            substitute_this_type(&mut ty, this_ty);
                            ProcParam {
                                mode: comptime_proc_param_mode(proc.comptime, &ty),
                                binding: Binding {
                                    name: param.name.clone(),
                                    definition_span: param.name_span,
                                    note: None,
                                    ty,
                                    reassignable: param.mutable,
                                    mutable: param.mutable,
                                },
                                constraints: Vec::new(),
                            }
                        })
                        .collect::<Vec<_>>();
                    let mut return_type = proc
                        .return_type
                        .as_ref()
                        .and_then(|ty| {
                            lower_comptime_type(ty)
                                .and_then(|ty| self.lower_type_in_frame(&ty, frame, effects))
                        })
                        .or_else(|| proc.return_type.as_ref().map(lower_type))
                        .unwrap_or(Type::Unit);
                    substitute_this_type(&mut return_type, this_ty);
                    let head = ProcHead {
                        decl_id,
                        container_id: parent_container_id,
                        canonical_path: parent_path.child(&proc.name),
                        name: proc.name.clone(),
                        definition_span: proc.name_span,
                        note: proc.note.clone(),
                        comptime: proc.comptime,
                        params,
                        return_type,
                    };
                    let proc_syntax = proc_syntax_from_head(&proc, &head);
                    effects.push(VmEffect::Register(RegistrationRequest::Proc {
                        head: head.clone(),
                        syntax: Some(proc_syntax),
                        provenance: provenance.clone(),
                    }));
                    effects.push(VmEffect::Register(RegistrationRequest::ContainerMember {
                        container_id: parent_container_id,
                        member_decl_id: head.decl_id,
                        provenance: provenance.clone(),
                    }));
                }
                syntax::ItemSyntax::Const(item) => {
                    let item = instantiate_const_syntax(item, frame);
                    let decl_id = DeclId(*self.next_decl_id);
                    *self.next_decl_id += 1;
                    let head = ConstHead {
                        decl_id,
                        container_id: parent_container_id,
                        canonical_path: parent_path.child(&item.name),
                        name: item.name.clone(),
                        definition_span: item.name_span,
                        note: item.note.clone(),
                    };
                    effects.push(VmEffect::Register(RegistrationRequest::Const {
                        head: head.clone(),
                        syntax: Some(item),
                        provenance: provenance.clone(),
                    }));
                    effects.push(VmEffect::Register(RegistrationRequest::ContainerMember {
                        container_id: parent_container_id,
                        member_decl_id: head.decl_id,
                        provenance: provenance.clone(),
                    }));
                }
                syntax::ItemSyntax::Struct(_)
                | syntax::ItemSyntax::Protocol(_)
                | syntax::ItemSyntax::Tag(_)
                | syntax::ItemSyntax::Error(_) => self.diagnostics.push(Diagnostic::error(
                    "generated anonymous structs currently only support nested `proc` and `const` items",
                    Some(provenance.origin_span),
                )),
            }
        }
    }

    fn local_struct_display(&self, frame: &ComptimeFrame, binding_name: &str) -> String {
        if frame.arg_displays.is_empty() {
            format!("{}::{}", frame.proc_head.name, binding_name)
        } else {
            format!(
                "{}({})::{}",
                frame.proc_head.name,
                frame.arg_displays.join(", "),
                binding_name
            )
        }
    }

    fn call_provenance(&self, frame: &ComptimeFrame) -> Provenance {
        let declared = call_declared_module(frame, self.module_envs);
        Provenance {
            origin_module_key: declared.module_key.clone(),
            origin_span: frame.call_span,
            origin_decl_id: Some(frame.proc_head.decl_id),
            origin_container_id: Some(frame.proc_head.container_id),
            instantiation_key: Some(InstantiationKey(frame.arg_displays.join(","))),
        }
    }

    fn call_provenance_from_call(&self, call: &ComptimeCall<'a>) -> Provenance {
        Provenance {
            origin_module_key: call.declared.module_key.clone(),
            origin_span: call.call_span,
            origin_decl_id: Some(call.proc_head.decl_id),
            origin_container_id: Some(call.proc_head.container_id),
            instantiation_key: Some(InstantiationKey(call.arg_displays.join(","))),
        }
    }

    fn lower_builtin_type_in_frame(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        match builtin {
            "This" if args.is_empty() => Some(Type::Aggregate(AggregateType::unresolved(
                "@This()".to_string(),
            ))),
            "slice" => {
                if args.len() != 2 {
                    self.diagnostics
                        .push(Diagnostic::error("@slice expects 2 arguments", Some(span)));
                    return None;
                }
                let allocator = match self.eval_expr(&args[0], frame, effects)? {
                    ComptimeValue::Allocator(allocator) => allocator,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@slice expects an `Allocator` as its first argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                let element = match self.eval_expr(&args[1], frame, effects)? {
                    ComptimeValue::Type(ty) => ty,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@slice expects a type as its second argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                Some(Type::Slice {
                    element: Arc::new(element),
                    zero_terminated: false,
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                })
            }
            "ptr" => {
                if args.len() != 2 {
                    self.diagnostics
                        .push(Diagnostic::error("@ptr expects 2 arguments", Some(span)));
                    return None;
                }
                let allocator = match self.eval_expr(&args[0], frame, effects)? {
                    ComptimeValue::Allocator(allocator) => allocator,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@ptr expects an `Allocator` as its first argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                let pointee = match self.eval_expr(&args[1], frame, effects)? {
                    ComptimeValue::Type(ty) => ty,
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "@ptr expects a type as its second argument",
                            Some(span),
                        ));
                        return None;
                    }
                };
                Some(Type::Pointer {
                    pointee: Arc::new(pointee),
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                })
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    format!("unknown builtin type constructor `@{builtin}`"),
                    Some(span),
                ));
                None
            }
        }
    }
}

fn display_comptime_value(value: &ComptimeValue) -> String {
    match value {
        ComptimeValue::Type(ty) => ty.display(),
        ComptimeValue::Allocator(allocator) => allocator.display().to_string(),
        ComptimeValue::Enum(value) => format!(".{value}"),
        ComptimeValue::Target(target) => format!("<target:{}>", target.kind_name()),
        ComptimeValue::TargetKind(value) => value.display().to_string(),
        ComptimeValue::TargetArch(value) => value.display().to_string(),
        ComptimeValue::TargetOs(value) => value.display().to_string(),
        ComptimeValue::Link(link) => match link.kind {
            LinkDirectiveKind::SystemLibrary => format!("@systemLibrary({:?})", link.name),
            LinkDirectiveKind::JsModule => format!("@jsModule({:?})", link.name),
        },
        ComptimeValue::LinkSet(links) => format!("<link-set:{}>", links.len()),
        ComptimeValue::Int(value) => value.to_string(),
        ComptimeValue::Bool(value) => value.to_string(),
        ComptimeValue::String(value) => format!("{value:?}"),
        ComptimeValue::StructLiteral { span, .. } => format!("<anonymous-struct@{}>", span.start),
    }
}

fn comptime_value_from_semantic_value(value: &Value) -> Option<ComptimeValue> {
    match value {
        Value::Int(value) => Some(ComptimeValue::Int(*value)),
        Value::Float(_) => None,
        Value::Bool(value) => Some(ComptimeValue::Bool(*value)),
        Value::String(value) => Some(ComptimeValue::String(value.clone())),
        Value::Struct(_) | Value::Array(_) => None,
        Value::Allocator(value) => Some(ComptimeValue::Allocator(*value)),
        Value::TargetKind(value) => Some(ComptimeValue::TargetKind(*value)),
        Value::TargetArch(value) => Some(ComptimeValue::TargetArch(*value)),
        Value::TargetOs(value) => Some(ComptimeValue::TargetOs(*value)),
        Value::Type(value) => Some(ComptimeValue::Type(value.clone())),
        Value::Abi(_)
        | Value::Null(_)
        | Value::OptionNone
        | Value::OptionSome(_)
        | Value::Builtin(_)
        | Value::ExternProc { .. }
        | Value::ProcRef { .. } => None,
    }
}

fn comptime_tag_name(value: &ComptimeValue) -> Option<&str> {
    match value {
        ComptimeValue::Enum(value) => Some(value.as_str()),
        ComptimeValue::TargetKind(value) => Some(match value {
            TargetKindValue::Native => "native",
            TargetKindValue::JavaScript => "javascript",
        }),
        ComptimeValue::TargetArch(value) => Some(match value {
            TargetArchValue::None => "none",
            TargetArchValue::X86_64 => "x86_64",
            TargetArchValue::Aarch64 => "aarch64",
        }),
        ComptimeValue::TargetOs(value) => Some(match value {
            TargetOsValue::None => "none",
            TargetOsValue::Linux => "linux",
        }),
        _ => None,
    }
}

fn target_kind_value(value: TargetKind) -> TargetKindValue {
    match value {
        TargetKind::Native => TargetKindValue::Native,
        TargetKind::JavaScript => TargetKindValue::JavaScript,
    }
}

fn target_arch_value(value: TargetArch) -> TargetArchValue {
    match value {
        TargetArch::None => TargetArchValue::None,
        TargetArch::X86_64 => TargetArchValue::X86_64,
        TargetArch::Aarch64 => TargetArchValue::Aarch64,
    }
}

fn target_os_value(value: TargetOs) -> TargetOsValue {
    match value {
        TargetOs::None => TargetOsValue::None,
        TargetOs::Linux => TargetOsValue::Linux,
    }
}

fn comptime_instantiation_display(proc_head: &ProcHead, arg_displays: &[String]) -> String {
    format!(
        "{}({})",
        proc_head.canonical_path.segments.join("."),
        arg_displays.join(", ")
    )
}

fn vm_effects_to_requests(effects: Vec<VmEffect>) -> Vec<RegistrationRequest> {
    effects
        .into_iter()
        .map(|effect| match effect {
            VmEffect::Register(request) => request,
        })
        .collect()
}

fn call_provenance(call: &ComptimeCall<'_>) -> Provenance {
    Provenance {
        origin_module_key: call.declared.module_key.clone(),
        origin_span: call.call_span,
        origin_decl_id: Some(call.proc_head.decl_id),
        origin_container_id: Some(call.proc_head.container_id),
        instantiation_key: Some(InstantiationKey(call.arg_displays.join(","))),
    }
}

pub(crate) fn format_comptime_arg_syntax(expr: &syntax::ExprSyntax) -> String {
    match expr {
        syntax::ExprSyntax::Int(value, _) => value.to_string(),
        syntax::ExprSyntax::Float(bits, _) => f64::from_bits(*bits).to_string(),
        syntax::ExprSyntax::Bool(value, _) => value.to_string(),
        syntax::ExprSyntax::String(value, _) => format!("{value:?}"),
        syntax::ExprSyntax::Type(ty) => format_type_syntax(ty),
        syntax::ExprSyntax::Name(name) => name.name.clone(),
        syntax::ExprSyntax::InferredMember(name) => format!(".{}", name.name),
        syntax::ExprSyntax::Builtin(name) => format!("@{}", name.name),
        syntax::ExprSyntax::AddressOf(expr, _) => {
            format!("^{}", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::Deref(expr, _) => {
            format!("{}^", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::Field(base, field) => {
            format!("{}.{}", format_comptime_arg_syntax(base), field.name)
        }
        syntax::ExprSyntax::Call(callee, args) => format!(
            "{}({})",
            format_comptime_arg_syntax(callee),
            args.iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::ExprSyntax::TagValue(callee, value, _) => {
            let mut formatted = format!("{}{{", format_comptime_arg_syntax(callee));
            if let Some(value) = value {
                formatted.push_str(&format_comptime_arg_syntax(value));
            }
            formatted.push('}');
            formatted
        }
        syntax::ExprSyntax::Try(expr, _) => {
            format!("try {}", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::OrElse(expr, fallback, _) => format!(
            "{} orelse {}",
            format_comptime_arg_syntax(expr),
            format_comptime_arg_syntax(fallback)
        ),
        syntax::ExprSyntax::Catch { expr, .. } => {
            format!("{} catch {{ ... }}", format_comptime_arg_syntax(expr))
        }
        syntax::ExprSyntax::Neg(expr, _) => format!("-{}", format_comptime_arg_syntax(expr)),
        syntax::ExprSyntax::Not(expr, _) => format!("not {}", format_comptime_arg_syntax(expr)),
        syntax::ExprSyntax::Binary(lhs, op, rhs, _) => format!(
            "{} {} {}",
            format_comptime_arg_syntax(lhs),
            match op {
                syntax::BinaryOpSyntax::Eq => "==",
                syntax::BinaryOpSyntax::Lt => "<",
                syntax::BinaryOpSyntax::Le => "<=",
                syntax::BinaryOpSyntax::Gt => ">",
                syntax::BinaryOpSyntax::Ge => ">=",
                syntax::BinaryOpSyntax::Add => "+",
                syntax::BinaryOpSyntax::Sub => "-",
                syntax::BinaryOpSyntax::Mul => "*",
                syntax::BinaryOpSyntax::Div => "/",
                syntax::BinaryOpSyntax::Rem => "%",
                syntax::BinaryOpSyntax::FloatAdd => "+.",
                syntax::BinaryOpSyntax::FloatSub => "-.",
                syntax::BinaryOpSyntax::FloatMul => "*.",
                syntax::BinaryOpSyntax::FloatDiv => "/.",
                syntax::BinaryOpSyntax::FloatRem => "%.",
                syntax::BinaryOpSyntax::FloatEq => "==.",
                syntax::BinaryOpSyntax::FloatLt => "<.",
                syntax::BinaryOpSyntax::FloatLe => "<=.",
                syntax::BinaryOpSyntax::FloatGt => ">.",
                syntax::BinaryOpSyntax::FloatGe => ">=.",
                syntax::BinaryOpSyntax::AddWrap => "+%",
                syntax::BinaryOpSyntax::SubWrap => "-%",
                syntax::BinaryOpSyntax::MulWrap => "*%",
                syntax::BinaryOpSyntax::BitAnd => "bAnd",
                syntax::BinaryOpSyntax::BitOr => "bOr",
                syntax::BinaryOpSyntax::BitXor => "bXor",
                syntax::BinaryOpSyntax::BitShl => "bShl",
                syntax::BinaryOpSyntax::BitShr => "bShr",
                syntax::BinaryOpSyntax::BitRotL => "bRotL",
                syntax::BinaryOpSyntax::BitRotR => "bRotR",
            },
            format_comptime_arg_syntax(rhs)
        ),
        syntax::ExprSyntax::StructType(members, _) => format!(
            "struct {{ {} }}",
            members
                .iter()
                .map(|member| match member {
                    syntax::StructMemberSyntax::Field(field) => {
                        format!("{}: {}", field.name, format_type_syntax(&field.ty))
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Directive(_)) => {
                        "@directive".to_string()
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Proc(proc)) => {
                        format!("{} :: proc(..)", proc.name)
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Const(item)) => {
                        format!("{} :: ...", item.name)
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Struct(item)) => {
                        format!("{} :: struct {{ .. }}", item.name)
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Tag(item)) => {
                        format!("{} :: tag {{ .. }}", item.name)
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Error(item)) => {
                        format!("{} :: error {{ .. }}", item.name)
                    }
                    syntax::StructMemberSyntax::Item(syntax::ItemSyntax::Protocol(item)) => {
                        format!("{} :: protocol {{ .. }}", item.name)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::ExprSyntax::StructValue(ty, fields, _) => format!(
            "{}.{{ {} }}",
            format_type_syntax(ty),
            fields
                .iter()
                .map(|field| format!(
                    "{}: {}",
                    field.name,
                    format_comptime_arg_syntax(&field.value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::ExprSyntax::ArrayValue(values, _) => format!(
            "[{}]",
            values
                .iter()
                .map(format_comptime_arg_syntax)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        syntax::ExprSyntax::Index(base, index, _) => format!(
            "{}[{}]",
            format_comptime_arg_syntax(base),
            format_comptime_arg_syntax(index)
        ),
        syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => format!(
            "{}[{}..{}]",
            format_comptime_arg_syntax(base),
            format_comptime_arg_syntax(start),
            end.as_ref()
                .map(|end| format_comptime_arg_syntax(end))
                .unwrap_or_default()
        ),
    }
}

fn resolve_named_comptime_value(name: &str, declared: &DeclaredModule) -> Option<ComptimeValue> {
    if let Some(value) = builtin_named_comptime_value(name) {
        return Some(value);
    }
    declared.source_heads.iter().find_map(|head| match head {
        DeclHead::Struct(item) if item.name == name => {
            Some(ComptimeValue::Type(Type::Aggregate(AggregateType {
                decl_id: item.decl_id,
                module_key: Some(item.canonical_path.module.clone()),
                name: item.name.clone(),
            })))
        }
        DeclHead::Protocol(_) | DeclHead::Const(_) | DeclHead::Proc(_) | DeclHead::Struct(_) => {
            None
        }
    })
}

fn builtin_named_comptime_value(name: &str) -> Option<ComptimeValue> {
    match name {
        ".c_alloc" => return Some(ComptimeValue::Allocator(AllocatorKind::C)),
        ".arena_alloc" => return Some(ComptimeValue::Allocator(AllocatorKind::Arena)),
        ".stack" => return Some(ComptimeValue::Allocator(AllocatorKind::Stack)),
        ".native" => return Some(ComptimeValue::Enum("native".to_string())),
        ".javascript" => return Some(ComptimeValue::Enum("javascript".to_string())),
        ".none" => return Some(ComptimeValue::Enum("none".to_string())),
        ".linux" => return Some(ComptimeValue::Enum("linux".to_string())),
        ".x86_64" => return Some(ComptimeValue::Enum("x86_64".to_string())),
        ".aarch64" => return Some(ComptimeValue::Enum("aarch64".to_string())),
        _ => {}
    }
    Some(ComptimeValue::Type(match name {
        "type" => Type::Type,
        "Allocator" => Type::Allocator,
        "GC" => Type::Gc,
        "Abi" => Type::Abi,
        "Target" => Type::Target,
        "TargetKind" => Type::TargetKind,
        "TargetArch" => Type::TargetArch,
        "TargetOs" => Type::TargetOs,
        "Link" => Type::Link,
        "LinkSet" => Type::LinkSet,
        "bool" => Type::Bool,
        "i8" => Type::I8,
        "i16" => Type::I16,
        "i32" => Type::I32,
        "i64" => Type::I64,
        "u8" => Type::U8,
        "u16" => Type::U16,
        "u32" => Type::U32,
        "u64" => Type::U64,

        "f32" => Type::F32,
        "f64" => Type::F64,
        "string" => Type::String,
        "void" => Type::Unit,
        _ => return None,
    }))
}

fn comptime_proc_param_mode(proc_is_comptime: bool, ty: &Type) -> ParamMode {
    if proc_is_comptime {
        ParamMode::Comptime
    } else {
        match ty {
            Type::Type
            | Type::Abi
            | Type::Target
            | Type::TargetKind
            | Type::TargetArch
            | Type::TargetOs
            | Type::Link
            | Type::LinkSet => ParamMode::Comptime,
            _ => ParamMode::Runtime,
        }
    }
}

fn substitute_this_type(ty: &mut Type, this_ty: &Type) {
    match ty {
        Type::Slice { element, .. }
        | Type::UnknownArray { element, .. }
        | Type::FixedArray { element, .. } => substitute_this_type(Arc::make_mut(element), this_ty),
        Type::Option(inner) => substitute_this_type(Arc::make_mut(inner), this_ty),
        Type::ErrorUnion { error, payload } => {
            substitute_this_type(Arc::make_mut(error), this_ty);
            substitute_this_type(Arc::make_mut(payload), this_ty);
        }
        Type::Pointer { pointee, .. } => substitute_this_type(Arc::make_mut(pointee), this_ty),
        Type::Aggregate(aggregate) if aggregate.name == "@This()" => {
            *ty = this_ty.clone();
        }
        _ => {}
    }
}

impl<'a, 'b> RegistrationRequestCollector<'a, 'b> {
    fn new(ctx: &'a mut ComptimeCollectionCtx<'a, 'b>) -> Self {
        Self { ctx }
    }

    fn collect_module(&mut self, module: &syntax::ModuleSyntax) {
        self.collect_items(&module.items, self.ctx.current_declared.root_container);
    }

    fn collect_items(&mut self, items: &[syntax::ItemSyntax], container_id: ContainerId) {
        for item in items {
            self.collect_item(item, container_id);
        }
    }

    fn collect_item(&mut self, item: &syntax::ItemSyntax, container_id: ContainerId) {
        match item {
            syntax::ItemSyntax::Directive(_) => {}
            syntax::ItemSyntax::Struct(item) => self.collect_struct(item, container_id),
            syntax::ItemSyntax::Tag(_)
            | syntax::ItemSyntax::Protocol(_)
            | syntax::ItemSyntax::Error(_)
            | syntax::ItemSyntax::Const(_) => {}
            syntax::ItemSyntax::Proc(proc) => self.collect_proc(proc, container_id),
        }
    }

    fn collect_struct(&mut self, item: &syntax::StructSyntax, parent_container_id: ContainerId) {
        let Some(struct_head) = self
            .ctx
            .current_declared
            .source_heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Struct(head)
                    if head.name == item.name
                        && head.parent_container_id == parent_container_id =>
                {
                    Some(head)
                }
                DeclHead::Protocol(_)
                | DeclHead::Const(_)
                | DeclHead::Proc(_)
                | DeclHead::Struct(_) => None,
            })
        else {
            return;
        };
        for member in &item.members {
            match member {
                syntax::StructMemberSyntax::Field(field) => {
                    self.collect_type(&field.ty, struct_head.container_id)
                }
                syntax::StructMemberSyntax::Item(item) => {
                    self.collect_item(item, struct_head.container_id)
                }
            }
        }
    }

    fn collect_proc(&mut self, proc: &syntax::ProcSyntax, container_id: ContainerId) {
        let Some(proc_head) = self
            .ctx
            .current_declared
            .source_heads
            .iter()
            .find_map(|head| match head {
                DeclHead::Proc(head)
                    if head.name == proc.name && head.container_id == container_id =>
                {
                    Some(head)
                }
                DeclHead::Protocol(_)
                | DeclHead::Struct(_)
                | DeclHead::Const(_)
                | DeclHead::Proc(_) => None,
            })
        else {
            return;
        };
        for param in &proc.params {
            self.collect_type(&param.ty, proc_head.container_id);
        }
        if let Some(return_type) = &proc.return_type {
            self.collect_type(return_type, proc_head.container_id);
        }
        for statement in &proc.body.statements {
            match statement {
                syntax::StmtSyntax::Binding(binding) => {
                    if let Some(ty) = &binding.ty {
                        self.collect_type(ty, proc_head.container_id);
                    }
                }
                syntax::StmtSyntax::Match(match_stmt) => {
                    self.collect_expr(&match_stmt.value, proc_head.container_id)
                }
                syntax::StmtSyntax::For(for_stmt) => match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => {
                        self.collect_expr(expr, proc_head.container_id)
                    }
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        self.collect_expr(start, proc_head.container_id);
                        self.collect_expr(end, proc_head.container_id);
                    }
                },
                syntax::StmtSyntax::Assign(_)
                | syntax::StmtSyntax::Give(_)
                | syntax::StmtSyntax::Defer(_)
                | syntax::StmtSyntax::Break(_)
                | syntax::StmtSyntax::Continue(_)
                | syntax::StmtSyntax::While(_)
                | syntax::StmtSyntax::Return(_)
                | syntax::StmtSyntax::Expr(_) => {}
            }
        }
    }

    fn collect_type(&mut self, ty: &syntax::TypeSyntax, container_id: ContainerId) {
        match ty {
            syntax::TypeSyntax::Call {
                callee, args, span, ..
            } => {
                for arg in args {
                    self.collect_expr(arg, container_id);
                }
                let callee = callee
                    .iter()
                    .map(|segment| segment.name.clone())
                    .collect::<Vec<_>>();
                collect_comptime_call(&callee, container_id, args, *span, true, self.ctx);
            }
            syntax::TypeSyntax::BuiltinCall { args, .. } => {
                for arg in args {
                    self.collect_expr(arg, container_id);
                }
            }
            syntax::TypeSyntax::Slice { element, .. }
            | syntax::TypeSyntax::UnknownArray { element, .. }
            | syntax::TypeSyntax::FixedArray { element, .. } => {
                self.collect_type(element, container_id)
            }
            syntax::TypeSyntax::Option { inner, .. } => self.collect_type(inner, container_id),
            syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
                self.collect_type(error, container_id);
                self.collect_type(payload, container_id);
            }
            syntax::TypeSyntax::Pointer { pointee, .. } => self.collect_type(pointee, container_id),
            syntax::TypeSyntax::Proc {
                params,
                return_type,
                ..
            } => {
                for param in params {
                    self.collect_type(&param.ty, container_id);
                }
                if let Some(return_type) = return_type {
                    self.collect_type(return_type, container_id);
                }
            }
            syntax::TypeSyntax::Named { .. } | syntax::TypeSyntax::Path { .. } => {}
        }
    }

    fn collect_expr(&mut self, expr: &syntax::ExprSyntax, container_id: ContainerId) {
        match expr {
            syntax::ExprSyntax::StructType(members, _) => {
                for member in members {
                    if let syntax::StructMemberSyntax::Field(field) = member {
                        self.collect_type(&field.ty, container_id);
                    }
                }
            }
            syntax::ExprSyntax::Type(ty) => self.collect_type(ty, container_id),
            syntax::ExprSyntax::StructValue(ty, fields, _) => {
                self.collect_type(ty, container_id);
                for field in fields {
                    self.collect_expr(&field.value, container_id);
                }
            }
            syntax::ExprSyntax::ArrayValue(values, _) => {
                for value in values {
                    self.collect_expr(value, container_id);
                }
            }
            syntax::ExprSyntax::Call(callee, args) => {
                for arg in args {
                    self.collect_expr(arg, container_id);
                }
                if let Some(callee) = lower_comptime_callee(callee) {
                    collect_comptime_call(
                        &callee,
                        container_id,
                        args,
                        syntax_expr_span(expr),
                        false,
                        self.ctx,
                    );
                }
            }
            syntax::ExprSyntax::TagValue(callee, value, _) => {
                self.collect_expr(callee, container_id);
                if let Some(value) = value {
                    self.collect_expr(value, container_id);
                }
            }
            syntax::ExprSyntax::Index(base, index, _) => {
                self.collect_expr(base, container_id);
                self.collect_expr(index, container_id);
            }
            syntax::ExprSyntax::SliceRange {
                base, start, end, ..
            } => {
                self.collect_expr(base, container_id);
                self.collect_expr(start, container_id);
                if let Some(end) = end {
                    self.collect_expr(end, container_id);
                }
            }
            syntax::ExprSyntax::Try(inner, _) => self.collect_expr(inner, container_id),
            syntax::ExprSyntax::OrElse(inner, fallback, _) => {
                self.collect_expr(inner, container_id);
                self.collect_expr(fallback, container_id);
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding: _,
                block,
                ..
            } => {
                self.collect_expr(expr, container_id);
                for statement in &block.statements {
                    match statement {
                        syntax::StmtSyntax::Give(value) => self.collect_expr(value, container_id),
                        syntax::StmtSyntax::Binding(binding) => {
                            if let Some(ty) = &binding.ty {
                                self.collect_type(ty, container_id);
                            }
                        }
                        syntax::StmtSyntax::Match(match_stmt) => {
                            self.collect_expr(&match_stmt.value, container_id)
                        }
                        syntax::StmtSyntax::For(for_stmt) => match &for_stmt.source {
                            syntax::ForSourceSyntax::Expr(expr) => {
                                self.collect_expr(expr, container_id)
                            }
                            syntax::ForSourceSyntax::Range { start, end, .. } => {
                                self.collect_expr(start, container_id);
                                self.collect_expr(end, container_id);
                            }
                        },
                        syntax::StmtSyntax::Assign(_)
                        | syntax::StmtSyntax::Defer(_)
                        | syntax::StmtSyntax::Break(_)
                        | syntax::StmtSyntax::Continue(_)
                        | syntax::StmtSyntax::While(_)
                        | syntax::StmtSyntax::Return(_)
                        | syntax::StmtSyntax::Expr(_) => {}
                    }
                }
            }
            syntax::ExprSyntax::AddressOf(inner, _)
            | syntax::ExprSyntax::Deref(inner, _)
            | syntax::ExprSyntax::Field(inner, _) => self.collect_expr(inner, container_id),
            syntax::ExprSyntax::Neg(inner, _) | syntax::ExprSyntax::Not(inner, _) => {
                self.collect_expr(inner, container_id)
            }
            syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
                self.collect_expr(lhs, container_id);
                self.collect_expr(rhs, container_id);
            }
            syntax::ExprSyntax::Int(_, _)
            | syntax::ExprSyntax::Float(_, _)
            | syntax::ExprSyntax::Bool(_, _)
            | syntax::ExprSyntax::String(_, _)
            | syntax::ExprSyntax::Name(_)
            | syntax::ExprSyntax::InferredMember(_)
            | syntax::ExprSyntax::Builtin(_) => {}
        }
    }
}
