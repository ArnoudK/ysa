use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path},
    sync::Arc,
};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

use crate::builtins::resolve_import_target;
use crate::comptime::comptime_vm::GeneratedStructLiteral;
use crate::elaboration::{next_generated_container_id, next_generated_decl_id};
use crate::syntax_visit::SyntaxVisitor;
use crate::typecheck::{lower_type, syntax_expr_span};
use crate::{
    AggregateKind, AggregateType, AllocatorKind, Binding, CanonicalPath, ConstHead, Container,
    ContainerId, ContainerKind, DeclHead, DeclId, DeclInfo, DeclTable, DeclaredModule, FieldDecl,
    InstantiationKey, LinkCollectionResult, LinkDirective, LinkDirectiveKind, ModuleKey, ParamMode,
    ProcHead, ProcParam, ProcParams, ProcTypeParam, ProtocolConstraints, Provenance,
    RegistrationRequest, RequestCollectionResult, StructDecl, SymbolInterner, Type, Value,
    Visibility, collect_decl_table,
};

mod comptime_collector;
#[path = "comptime_vm.rs"]
mod comptime_vm;
mod conversion;
mod instantiate;
mod lowering;
mod model;
mod support;

use conversion::{comptime_tag_name, comptime_value_from_semantic_value, display_comptime_value};
pub use instantiate::instantiate_proc_syntax_with_type_args;
use instantiate::{
    comptime_arg_display_in_frame, instantiate_const_syntax, instantiate_proc_syntax,
    type_syntax_from_comptime_expr_in_frame, type_syntax_from_comptime_value,
    type_syntax_to_expr_syntax,
};
use lowering::{lower_comptime_body, lower_comptime_expr, lower_comptime_type};
pub use model::ComptimeModuleInput;
use model::{
    ComptimeCall, ComptimeCollectionCtx, ComptimeExprIr, ComptimeFieldIr, ComptimeFrame,
    ComptimeInstantiation, ComptimeInstantiations, ComptimeMatchArmIr, ComptimeModuleEnv,
    ComptimeModuleEnvs, ComptimeProcDef, ComptimeStmtIr, ComptimeStructMemberIr, ComptimeTypeIr,
    ComptimeValue, ComptimeVm, ComptimeVmResult, RegistrationRequestCollector, VmEffect,
};
pub(crate) use support::format_comptime_arg_syntax;
use support::{
    builtin_named_comptime_value, call_provenance, comptime_instantiation_display,
    comptime_proc_param_mode, resolve_named_comptime_value, substitute_this_type,
    vm_effects_to_requests,
};

fn lower_comptime_callee(expr: &syntax::ExprSyntax) -> Option<Vec<String>> {
    let mut callee = Vec::new();
    push_comptime_callee(expr, &mut callee)?;
    Some(callee)
}

fn push_comptime_callee(expr: &syntax::ExprSyntax, callee: &mut Vec<String>) -> Option<()> {
    match expr {
        syntax::ExprSyntax::Name(name) => {
            callee.push(name.name.clone());
            Some(())
        }
        syntax::ExprSyntax::Field(base, field) => {
            push_comptime_callee(base, callee)?;
            callee.push(field.name.clone());
            Some(())
        }
        _ => None,
    }
}

fn display_string_segments(segments: &[String], separator: &str) -> String {
    let mut display = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            display.push_str(separator);
        }
        display.push_str(segment);
    }
    display
}

fn collect_comptime_call(
    callee: &[String],
    container_id: ContainerId,
    args: &[syntax::ExprSyntax],
    span: Span,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) {
    let arg_displays = args
        .iter()
        .map(format_comptime_arg_syntax)
        .collect::<Vec<_>>();
    let callee_display = display_string_segments(callee, ".");
    let requested_display = format!("{}({})", callee_display, arg_displays.join(", "));
    let Some(target) = resolve_comptime_proc(
        ctx.module_envs,
        &ctx.current_declared.module_key,
        container_id,
        callee,
    ) else {
        ctx.diagnostics.push(Diagnostic::unknown_comptime_proc(
            callee_display,
            Some(span),
        ));
        return;
    };

    let mut vm = ComptimeVm::new(
        ctx.module_envs,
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
        ctx.diagnostics
            .push(Diagnostic::comptime_arguments_could_not_resolve(
                requested_display,
                Some(span),
            ));
        return;
    };
    let display = comptime_instantiation_display(target.proc_head, &arg_displays);
    if ctx.seen_instantiations.contains(
        &ctx.current_declared.module_key,
        &InstantiationKey::new(display.clone()),
    ) {
        return;
    }
    ctx.requests.extend(vm_effects_to_requests(arg_effects));
    let call = ComptimeCall {
        declared: target.declared,
        proc_syntax: target.proc_syntax,
        proc_head: target.proc_head,
        caller_module_key: ctx.current_declared.module_key.clone(),
        args: call_args,
        arg_type_syntaxes: vec![None; args.len()],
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
        ctx.diagnostics
            .push(Diagnostic::comptime_proc_could_not_evaluate(
                display,
                Some(span),
            ));
        return;
    };
    let ComptimeVmResult { value, effects } = eval_result;
    match value {
        ComptimeValue::Type(Type::Aggregate(_) | Type::Module(_)) => {
            ctx.requests.extend(vm_effects_to_requests(effects));
        }
        ref other => {
            ctx.diagnostics
                .push(Diagnostic::comptime_proc_return_type_required(
                    display,
                    display_comptime_value(other),
                    Some(span),
                ));
        }
    }
}

fn evaluate_comptime_call(
    call: &ComptimeCall<'_>,
    module_envs: &ComptimeModuleEnvs<'_>,
    seen_instantiations: &mut ComptimeInstantiations,
    next_decl_id: &mut u32,
    next_container_id: &mut u32,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ComptimeVmResult> {
    let display = comptime_instantiation_display(call.proc_head, &call.arg_displays);
    let instantiation_key = InstantiationKey::new(display.clone());
    let public_canonical_path = public_comptime_type_path(call);
    let mut vm = ComptimeVm::new(
        module_envs,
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
        let frame = comptime_result_frame(call);
        result.value = vm.instantiate_struct_literal(
            GeneratedStructLiteral {
                display,
                fields,
                items,
                span,
                canonical_path: public_canonical_path,
                provenance: call_provenance(call),
            },
            &frame,
            &mut result.effects,
        )?;
    } else if let ComptimeValue::Type(Type::Aggregate(aggregate)) = result.value.clone()
        && (aggregate.name.as_ref() != display
            || aggregate.module_key.as_ref() != Some(&public_canonical_path.module))
    {
        rewrite_exported_local_struct(
            &mut result.effects,
            &mut vm,
            &aggregate,
            &display,
            &public_canonical_path,
        );
        if let Some(instantiation) = vm
            .seen_instantiations
            .get(&public_canonical_path.module, &instantiation_key)
        {
            result.value = ComptimeValue::Type(Type::Aggregate(AggregateType {
                decl_id: instantiation.decl_id,
                module_key: Some(public_canonical_path.module.clone()),
                generated_identity: aggregate.generated_identity.clone(),
                name: display.into(),
            }));
        }
    } else if let ComptimeValue::Type(Type::Module(path)) = result.value.clone() {
        let syntax = module_alias_const_syntax(&display, &path, call, vm.diagnostics)?;
        let decl_id = DeclId(*vm.next_decl_id);
        *vm.next_decl_id += 1;
        let container_id = call.proc_head.container_id;
        let head = ConstHead {
            decl_id,
            container_id,
            canonical_path: public_canonical_path.clone(),
            source_name: SymbolInterner::new().name(&display, call.call_span),
            name: display.clone().into(),
            visibility: Visibility::Private,
            note: None,
        };
        result
            .effects
            .push(VmEffect::Register(RegistrationRequest::Const {
                head,
                syntax: Some(syntax),
                provenance: call_provenance(call),
            }));
        vm.seen_instantiations.insert(
            public_canonical_path.module.clone(),
            instantiation_key,
            ComptimeInstantiation {
                decl_id,
                container_id,
            },
        );
    }
    Some(result)
}

fn public_comptime_type_path(call: &ComptimeCall<'_>) -> CanonicalPath {
    let instantiation = InstantiationKey::from_arg_displays(&call.arg_displays);
    CanonicalPath {
        module: call.caller_module_key.clone(),
        segments: call.proc_head.canonical_path.segments.clone(),
        instantiation: Some(instantiation.as_str().into()),
    }
}

fn comptime_result_frame(call: &ComptimeCall<'_>) -> ComptimeFrame {
    ComptimeFrame {
        proc_head: call.proc_head.clone(),
        scope_module: call.caller_module_key.clone(),
        scope_container_id: call.proc_head.container_id,
        locals: call
            .proc_head
            .params
            .iter()
            .zip(call.args.iter())
            .map(|(param, arg)| (param.binding.name.clone(), arg.clone()))
            .collect(),
        local_type_syntaxes: HashMap::new(),
        arg_displays: call.arg_displays.clone(),
        call_span: call.call_span,
    }
}

fn module_alias_const_syntax(
    name: &str,
    module_path: &CanonicalPath,
    call: &ComptimeCall<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<syntax::ConstSyntax> {
    let import_target = match module_import_target(&call.declared.module_key, &module_path.module) {
        Ok(target) => target,
        Err(message) => {
            diagnostics.push(Diagnostic::compile_error(message, Some(call.call_span)));
            return None;
        }
    };
    Some(syntax::ConstSyntax {
        name: name.to_string(),
        name_span: call.call_span,
        note: None,
        value: syntax::ExprSyntax::Call(
            Box::new(syntax::ExprSyntax::Builtin(syntax::BuiltinExprSyntax {
                name: "import".to_string(),
                kind: syntax::BuiltinKind::Import,
                span: call.call_span,
            })),
            vec![syntax::ExprSyntax::String(import_target, call.call_span)],
        ),
    })
}

fn module_import_target(current: &ModuleKey, target: &ModuleKey) -> Result<String, String> {
    match (current, target) {
        (_, ModuleKey::Builtin(name)) if name.as_ref() == "builtin:builtin" => {
            Ok("builtin".to_string())
        }
        (ModuleKey::SourcePath(current), ModuleKey::SourcePath(target)) => {
            Ok(relative_source_import(current.as_ref(), target.as_ref()))
        }
        (current, target) => Err(format!(
            "cannot generate a module alias import from `{}` to `{}`",
            current.display(),
            target.display()
        )),
    }
}

fn relative_source_import(current: &str, target: &str) -> String {
    let current_dir = Path::new(current).parent().unwrap_or_else(|| Path::new(""));
    let target_path = Path::new(target);
    let current_components = normalized_path_components(current_dir);
    let target_components = normalized_path_components(target_path);
    let shared = current_components
        .iter()
        .zip(target_components.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let mut parts = Vec::new();
    parts.extend(std::iter::repeat_n(
        "..".to_string(),
        current_components.len().saturating_sub(shared),
    ));
    parts.extend(target_components[shared..].iter().cloned());
    assert!(
        !parts.is_empty(),
        "module alias import target `{target}` resolves to current directory"
    );
    let joined = parts.join("/");
    if joined.starts_with('.') {
        joined
    } else {
        format!("./{joined}")
    }
}

fn normalized_path_components(path: &Path) -> Vec<String> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                components.pop();
            }
            Component::Normal(part) => components.push(part.to_string_lossy().into_owned()),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    components
}

fn rewrite_exported_local_struct(
    effects: &mut [VmEffect],
    vm: &mut ComptimeVm<'_, '_>,
    aggregate: &AggregateType,
    public_name: &str,
    public_canonical_path: &CanonicalPath,
) {
    let Some(module_key) = aggregate.module_key.as_ref() else {
        return;
    };
    let Some(instantiation) = vm
        .seen_instantiations
        .find_by_identity(module_key, aggregate.decl_id)
    else {
        return;
    };
    let decl_id = instantiation.decl_id;
    let container_id = instantiation.container_id;
    let public_ty = Type::Aggregate(AggregateType {
        decl_id,
        module_key: Some(public_canonical_path.module.clone()),
        generated_identity: aggregate.generated_identity.clone(),
        name: public_name.into(),
    });
    let original_ty = Type::Aggregate(aggregate.clone());
    for effect in effects.iter_mut() {
        let VmEffect::Register(request) = effect;
        match request {
            RegistrationRequest::Struct {
                head, container, ..
            } if head.decl_id == decl_id => {
                head.name = public_name.into();
                head.canonical_path = public_canonical_path.clone();
                rewrite_type_aggregate_name(
                    &mut Type::Aggregate(AggregateType {
                        decl_id: head.decl_id,
                        module_key: Some(public_canonical_path.module.clone()),
                        generated_identity: head.generated_identity.clone(),
                        name: head.name.clone().into(),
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
            | RegistrationRequest::Const { .. }
            | RegistrationRequest::Specialization { .. } => {}
        }
    }
    vm.seen_instantiations.insert(
        public_canonical_path.module.clone(),
        InstantiationKey::new(public_name.to_string()),
        ComptimeInstantiation {
            decl_id,
            container_id,
        },
    );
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

/// Public collect registration requests with modules semantic operation.
pub fn collect_registration_requests_with_modules<'a>(
    current: ComptimeModuleInput<'_>,
    imported: impl IntoIterator<Item = ComptimeModuleInput<'a>>,
) -> RequestCollectionResult {
    let mut requests = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(current.declared);
    let mut next_container_id = next_generated_container_id(current.declared);
    let mut seen_instantiations = ComptimeInstantiations::default();
    let mut module_envs = ComptimeModuleEnvs::default();

    module_envs.insert(
        current.declared.module_key.clone(),
        build_comptime_module_env(current, &mut diagnostics),
    );
    for input in imported {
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

/// Public collect registration requests semantic operation.
#[must_use]
pub fn collect_registration_requests(
    module: &syntax::ModuleSyntax,
    declared: &DeclaredModule,
) -> RequestCollectionResult {
    collect_registration_requests_with_modules(
        ComptimeModuleInput { module, declared },
        std::iter::empty(),
    )
}

/// Public collect registration requests for proc with modules semantic operation.
pub fn collect_registration_requests_for_proc_with_modules<'a>(
    syntax: &syntax::ProcSyntax,
    head: &ProcHead,
    current: ComptimeModuleInput<'_>,
    imported: impl IntoIterator<Item = ComptimeModuleInput<'a>>,
) -> RequestCollectionResult {
    let mut declared = current.declared.clone();
    for source_head in &mut declared.source_heads {
        let DeclHead::Proc(proc_head) = source_head else {
            continue;
        };
        if proc_head.name == head.name && proc_head.container_id == head.container_id {
            *Arc::make_mut(proc_head) = head.clone();
            break;
        }
    }
    let mut requests = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(&declared);
    let mut next_container_id = next_generated_container_id(&declared);
    let mut seen_instantiations = ComptimeInstantiations::default();
    let mut module_envs = ComptimeModuleEnvs::default();

    module_envs.insert(
        declared.module_key.clone(),
        build_comptime_module_env(
            ComptimeModuleInput {
                module: current.module,
                declared: &declared,
            },
            &mut diagnostics,
        ),
    );
    for input in imported {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, &mut diagnostics),
        );
    }

    let mut ctx = ComptimeCollectionCtx {
        module_envs: &module_envs,
        current_declared: &declared,
        seen_instantiations: &mut seen_instantiations,
        next_decl_id: &mut next_decl_id,
        next_container_id: &mut next_container_id,
        requests: &mut requests,
        diagnostics: &mut diagnostics,
    };
    RegistrationRequestCollector::new(&mut ctx).collect_proc_body(syntax, head.container_id);

    RequestCollectionResult {
        requests,
        diagnostics,
    }
}

/// Public collect link directives with modules semantic operation.
#[must_use]
pub fn collect_link_directives_with_modules(
    current: ComptimeModuleInput<'_>,
    imported: &[ComptimeModuleInput<'_>],
) -> LinkCollectionResult {
    let mut directives = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(current.declared);
    let mut next_container_id = next_generated_container_id(current.declared);
    let mut seen_instantiations = ComptimeInstantiations::default();
    let mut module_envs = ComptimeModuleEnvs::default();

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, &mut diagnostics),
        );
    }

    let mut vm = ComptimeVm::new(
        &module_envs,
        &mut seen_instantiations,
        &mut next_decl_id,
        &mut next_container_id,
        &mut diagnostics,
    );

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        let mut root_interner = SymbolInterner::new();
        let root_proc = ProcHead {
            decl_id: DeclId(u32::MAX),
            origin_decl_id: None,
            container_id: input.declared.root_container,
            canonical_path: CanonicalPath::new(input.declared.module_key.clone()),
            source_name: root_interner.name("<module>", Span::new(0, 0)),
            name: "<module>".into(),
            visibility: Visibility::Private,
            note: None,
            comptime: true,
            params: ProcParams::new(),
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
    let mut decl_table =
        collect_decl_table(input.declared.source_heads.iter(), input.declared.module_id);
    collect_comptime_const_values(input, &mut decl_table, diagnostics);
    let mut proc_defs = model::ComptimeProcDefsById::default();
    collect_comptime_proc_defs(input, &mut proc_defs, diagnostics);

    ComptimeModuleEnv {
        declared: input.declared,
        decl_table,
        proc_defs,
    }
}

struct ComptimeConstValueCollector<'a, 'b> {
    input: ComptimeModuleInput<'a>,
    heads: &'a [DeclHead],
    matched: HashSet<DeclId>,
    decl_table: &'b mut DeclTable,
    diagnostics: &'b mut Vec<Diagnostic>,
}

impl<'a> ComptimeConstValueCollector<'a, '_> {
    fn const_head_for_syntax(&self, item: &syntax::ConstSyntax) -> Option<&'a ConstHead> {
        self.heads.iter().find_map(|head| match head {
            DeclHead::Const(head)
                if head.name == item.name && head.source_name.span == item.name_span =>
            {
                Some(head.as_ref())
            }
            _ => None,
        })
    }

    fn finish(self) {
        for head in self.heads {
            if let DeclHead::Const(head) = head
                && !self.matched.contains(&head.decl_id)
            {
                self.diagnostics.push(Diagnostic::compile_error(
                    format!(
                        "compiler could not associate declaration `{}` with its source syntax",
                        head.name
                    ),
                    Some(head.source_name.span),
                ));
            }
        }
    }
}

impl<'a> SyntaxVisitor<'a> for ComptimeConstValueCollector<'a, '_> {
    fn visit_const(&mut self, item: &'a syntax::ConstSyntax) {
        let Some(const_head) = self.const_head_for_syntax(item) else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not associate constant `{}` with its declaration",
                    item.name
                ),
                Some(item.name_span),
            ));
            return;
        };
        self.matched.insert(const_head.decl_id);
        if let Some(value) = comptime_decl_const_value(
            &item.value,
            const_head,
            self.input.declared,
            self.diagnostics,
        ) {
            let ty = match &value {
                Value::Type(ty) => ty.clone(),
                _ => self
                    .decl_table
                    .get_by_id(const_head.decl_id)
                    .map_or(Type::Unknown, |decl| decl.ty.clone()),
            };
            self.decl_table
                .update_value(const_head.decl_id, ty, Some(value));
        }
    }
}

fn collect_comptime_const_values(
    input: ComptimeModuleInput<'_>,
    decl_table: &mut DeclTable,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut collector = ComptimeConstValueCollector {
        input,
        heads: &input.declared.source_heads,
        matched: HashSet::new(),
        decl_table,
        diagnostics,
    };
    collector.visit_module(input.module);
    collector.finish();
}

struct ComptimeProcDefCollector<'a, 'b> {
    input: ComptimeModuleInput<'a>,
    heads: &'a [DeclHead],
    matched: HashSet<DeclId>,
    proc_defs: &'b mut model::ComptimeProcDefsById<'a>,
    diagnostics: &'b mut Vec<Diagnostic>,
}

impl<'a> ComptimeProcDefCollector<'a, '_> {
    fn proc_head_for_syntax(&self, item: &syntax::ProcSyntax) -> Option<&'a ProcHead> {
        self.heads.iter().find_map(|head| match head {
            DeclHead::Proc(head)
                if head.name == item.name && head.source_name.span == item.name_span =>
            {
                Some(head.as_ref())
            }
            _ => None,
        })
    }

    fn finish(self) {
        for head in self.heads {
            if let DeclHead::Proc(head) = head
                && !self.matched.contains(&head.decl_id)
            {
                self.diagnostics.push(Diagnostic::compile_error(
                    format!(
                        "compiler could not associate procedure `{}` with its source syntax",
                        head.name
                    ),
                    Some(head.source_name.span),
                ));
            }
        }
    }
}

impl<'a> SyntaxVisitor<'a> for ComptimeProcDefCollector<'a, '_> {
    fn visit_proc(&mut self, item: &'a syntax::ProcSyntax) {
        let Some(proc_head) = self.proc_head_for_syntax(item) else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not associate procedure `{}` with its declaration",
                    item.name
                ),
                Some(item.name_span),
            ));
            return;
        };
        self.matched.insert(proc_head.decl_id);
        if proc_head.comptime {
            self.proc_defs.insert(
                proc_head.decl_id,
                ComptimeProcDef {
                    proc_syntax: item,
                    proc_head,
                    declared: self.input.declared,
                },
            );
        }
    }
}

fn collect_comptime_proc_defs<'a>(
    input: ComptimeModuleInput<'a>,
    proc_defs: &mut model::ComptimeProcDefsById<'a>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut collector = ComptimeProcDefCollector {
        input,
        heads: &input.declared.source_heads,
        matched: HashSet::new(),
        proc_defs,
        diagnostics,
    };
    collector.visit_module(input.module);
    collector.finish();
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
                    diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
                        "@import",
                        "one string argument",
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
        _ => literal_comptime_value(expr),
    }
}

fn literal_comptime_value(expr: &syntax::ExprSyntax) -> Option<Value> {
    match expr {
        syntax::ExprSyntax::Int(value, _) => Some(Value::Int(*value)),
        syntax::ExprSyntax::Float(value, _) => Some(Value::Float(*value)),
        syntax::ExprSyntax::Bool(value, _) => Some(Value::Bool(*value)),
        syntax::ExprSyntax::String(value, _) => Some(Value::String(value.clone())),
        syntax::ExprSyntax::ArrayValue(values, _) => Some(Value::Array(
            values
                .iter()
                .map(literal_comptime_value)
                .collect::<Option<Vec<_>>>()?,
        )),
        syntax::ExprSyntax::StructValue(_, fields, _) => Some(Value::Struct(
            fields
                .iter()
                .map(|field| Some((field.name.clone(), literal_comptime_value(&field.value)?)))
                .collect::<Option<Vec<_>>>()?,
        )),
        syntax::ExprSyntax::TagValue(base, payload, _) => {
            let syntax::ExprSyntax::Field(owner, variant) = base.as_ref() else {
                return None;
            };
            Some(Value::Variant {
                type_name: lower_comptime_callee(owner)?.join("."),
                name: variant.name.clone(),
                payload: match payload.as_deref() {
                    Some(payload) => Some(Box::new(literal_comptime_value(payload)?)),
                    None => None,
                },
            })
        }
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
            generated_identity: item.generated_identity.clone(),
            name: item.name.clone().into(),
        })),
        DeclHead::Protocol(_) | DeclHead::Const(_) | DeclHead::Proc(_) | DeclHead::Struct(_) => {
            None
        }
    })
}

fn resolve_comptime_proc<'a>(
    module_envs: &'a ComptimeModuleEnvs<'a>,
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
        return resolve_comptime_proc_decl(module_envs, current_env, member_decl);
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
                let module_key = aggregate.module_key.as_ref()?;
                let env = module_envs.get(module_key)?;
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

    let owner = module_envs.get(&current_module_key)?;
    resolve_comptime_proc_decl(module_envs, owner, member_decl)
}

fn resolve_comptime_proc_decl<'a>(
    module_envs: &'a ComptimeModuleEnvs<'a>,
    owner: &'a ComptimeModuleEnv<'a>,
    decl: &DeclInfo,
) -> Option<ComptimeProcDef<'a>> {
    match decl.const_value.as_ref() {
        Some(Value::ProcRef {
            canonical_path,
            decl_id,
            ..
        }) => module_envs
            .get(&canonical_path.module)?
            .proc_defs
            .get(*decl_id),
        _ => owner.proc_defs.get(decl.decl_id),
    }
}

fn type_syntax_from_semantic_type(ty: &Type) -> Option<syntax::TypeSyntax> {
    let span = Span::new(0, 0);
    if let Some(kind) = builtin_type_kind(ty) {
        return Some(syntax::TypeSyntax::Builtin { kind, span });
    }

    match ty {
        Type::Slice {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::Slice {
            span,
            allocator: allocator_type_syntax(*allocator, span),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            element: Box::new(type_syntax_from_semantic_type(element)?),
        }),
        Type::UnknownArray {
            element,
            allocator,
            zero_terminated,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::UnknownArray {
            span,
            allocator: allocator_type_syntax(*allocator, span),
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
            allocator,
            mutable,
            ..
        } => Some(syntax::TypeSyntax::Pointer {
            span,
            allocator: allocator_type_syntax(*allocator, span),
            mutable: allocator.is_some() || *mutable,
            pointee: Box::new(type_syntax_from_semantic_type(pointee)?),
        }),
        Type::Proc {
            params,
            c_variadic,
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
            c_variadic: *c_variadic,
            return_type: Some(Box::new(type_syntax_from_semantic_type(return_type)?)),
        }),
        Type::Aggregate(aggregate) => Some(type_syntax_from_aggregate_name(&aggregate.name, span)),
        _ => None,
    }
}

fn allocator_type_syntax(
    allocator: Option<AllocatorKind>,
    span: Span,
) -> Option<Box<syntax::ExprSyntax>> {
    allocator.map(|allocator| {
        Box::new(syntax::ExprSyntax::InferredMember(syntax::NameExprSyntax {
            name: allocator.display().trim_start_matches('.').to_string(),
            span,
        }))
    })
}

fn builtin_type_kind(ty: &Type) -> Option<syntax::BuiltinTypeSyntax> {
    match ty {
        Type::Type => Some(syntax::BuiltinTypeSyntax::Type),
        Type::Allocator => Some(syntax::BuiltinTypeSyntax::Allocator),
        Type::Gc => Some(syntax::BuiltinTypeSyntax::Gc),
        Type::Abi => Some(syntax::BuiltinTypeSyntax::Abi),
        Type::Link => Some(syntax::BuiltinTypeSyntax::Link),
        Type::LinkSet => Some(syntax::BuiltinTypeSyntax::LinkSet),
        Type::Bool => Some(syntax::BuiltinTypeSyntax::Bool),
        Type::I8 => Some(syntax::BuiltinTypeSyntax::I8),
        Type::I16 => Some(syntax::BuiltinTypeSyntax::I16),
        Type::I32 => Some(syntax::BuiltinTypeSyntax::I32),
        Type::I64 => Some(syntax::BuiltinTypeSyntax::I64),
        Type::U8 => Some(syntax::BuiltinTypeSyntax::U8),
        Type::U16 => Some(syntax::BuiltinTypeSyntax::U16),
        Type::U32 => Some(syntax::BuiltinTypeSyntax::U32),
        Type::U64 => Some(syntax::BuiltinTypeSyntax::U64),
        Type::USize => Some(syntax::BuiltinTypeSyntax::USize),
        Type::ISize => Some(syntax::BuiltinTypeSyntax::ISize),
        Type::F32 => Some(syntax::BuiltinTypeSyntax::F32),
        Type::F64 => Some(syntax::BuiltinTypeSyntax::F64),
        Type::String => Some(syntax::BuiltinTypeSyntax::String),
        Type::Unit => Some(syntax::BuiltinTypeSyntax::Unit),
        Type::Slice { .. }
        | Type::MemoryOrder
        | Type::Atomic(_)
        | Type::UnknownArray { .. }
        | Type::FixedArray { .. }
        | Type::Option(_)
        | Type::ErrorUnion { .. }
        | Type::Pointer { .. }
        | Type::Proc { .. }
        | Type::DynamicProtocol(_)
        | Type::Aggregate(_)
        | Type::Flags { .. }
        | Type::Module(_)
        | Type::ConstInt
        | Type::ConstFloat
        | Type::Unknown => None,
    }
}

fn display_syntax_path_segments(segments: &[syntax::NameExprSyntax]) -> String {
    let mut display = String::new();
    for (index, segment) in segments.iter().enumerate() {
        if index > 0 {
            display.push('.');
        }
        display.push_str(&segment.name);
    }
    display
}

fn type_syntax_from_aggregate_name(name: &str, span: Span) -> syntax::TypeSyntax {
    if let Some((callee, args)) = parse_aggregate_call_syntax(name) {
        let callee_segments = callee
            .split('.')
            .map(|segment| syntax::NameExprSyntax {
                name: segment.to_string(),
                span,
            })
            .collect::<Vec<_>>();
        let args = args
            .into_iter()
            .filter_map(|arg| {
                let ty = type_syntax_from_aggregate_name(&arg, span);
                type_syntax_to_expr_syntax(ty)
            })
            .collect::<Vec<_>>();
        return syntax::TypeSyntax::Call {
            callee: callee_segments,
            callee_span: span,
            args,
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

fn parse_aggregate_call_syntax(name: &str) -> Option<(String, Vec<String>)> {
    let trimmed = name.trim();
    if !trimmed.ends_with(')') {
        return None;
    }
    let open_index = trimmed.find('(')?;
    let callee = trimmed[..open_index].trim();
    if callee.is_empty() {
        return None;
    }
    let args_text = &trimmed[open_index + 1..trimmed.len() - 1];
    let args = split_top_level_args(args_text)
        .into_iter()
        .map(|arg| arg.trim().to_string())
        .filter(|arg| !arg.is_empty())
        .collect::<Vec<_>>();
    Some((callee.to_string(), args))
}

fn split_top_level_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(text[start..index].to_string());
                start = index + 1;
            }
            _ => {}
        }
    }
    if start <= text.len() {
        args.push(text[start..].to_string());
    }
    args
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

// `ComptimeVm` methods moved to `comptime_vm.rs`.
