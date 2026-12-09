use std::{collections::HashMap, sync::Arc};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

use crate::comptime::vm::{GeneratedStructLiteral, VmExit, VmResult};
use crate::elaboration::{next_generated_container_id, next_generated_decl_id};
use crate::typecheck::syntax_expr_span;
use crate::{
    AggregateKind, AggregateType, Binding, CanonicalPath, ConstHead, Container, ContainerId,
    ContainerKind, DeclHead, DeclId, DeclaredModule, FieldDecl, InstantiationKey,
    LinkCollectionResult, LinkDirective, LinkDirectiveKind, ModuleKey, ModuleRoots, ParamMode,
    ProcHead, ProcParam, ProcParams, ProcTypeParam, ProtocolConstraints, Provenance,
    RegistrationRequest, RequestCollectionResult, StructDecl, SymbolInterner, Type, Visibility,
};

mod assertion;
mod comptime_collector;
mod const_eval;
mod conversion;
mod environment;
mod identity;
mod instantiate;
mod lowering;
mod model;
mod support;
mod type_exports;
mod type_syntax;
mod vm;

use comptime_collector::RegistrationRequestCollector;
use conversion::{comptime_tag_name, comptime_value_from_semantic_value, display_comptime_value};
use environment::{build_comptime_module_env, resolve_comptime_proc};
pub use instantiate::instantiate_proc_syntax_with_type_args;
use instantiate::{
    comptime_arg_display_in_frame, type_syntax_from_comptime_expr_in_frame,
    type_syntax_from_comptime_value,
};
use lowering::{lower_comptime_body, lower_comptime_expr, lower_comptime_type};
pub use model::ComptimeModuleInput;
pub use model::ComptimeValue;
use model::{
    ComptimeCall, ComptimeCollectionCtx, ComptimeExprIr, ComptimeFieldIr, ComptimeFrame,
    ComptimeInstantiation, ComptimeInstantiations, ComptimeLoopIr, ComptimeLoopSourceIr,
    ComptimeMatchArmIr, ComptimeModuleEnv, ComptimeModuleEnvs, ComptimeProcDef, ComptimeStmtIr,
    ComptimeStructMemberIr, ComptimeTypeIr, ComptimeVm, ComptimeVmResult, VmEffect,
};
pub(crate) use support::format_comptime_arg_syntax;
use support::{
    builtin_named_comptime_value, call_provenance, comptime_instantiation_display,
    comptime_proc_param_mode, origin_comptime_type_path, public_comptime_type_path,
    substitute_this_type, vm_effects_to_requests,
};
use type_exports::{module_alias_const_syntax, rewrite_exported_local_struct};
use type_syntax::{
    display_syntax_path_segments, proc_syntax_from_head, type_syntax_from_semantic_type,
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

/// Evaluates a collected call's arguments in the caller's scope, recording the
/// registration requests their evaluation produced.
fn evaluate_call_arguments(
    proc_head: &ProcHead,
    container_id: ContainerId,
    args: &[syntax::ExprSyntax],
    span: Span,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) -> Option<Vec<ComptimeValue>> {
    let mut vm = ComptimeVm::new(
        ctx.module_envs,
        &ctx.current_declared.module_key,
        ctx.seen_instantiations,
        ctx.next_decl_id,
        ctx.next_container_id,
        ctx.diagnostics,
    );
    let mut frame = ComptimeFrame {
        proc_head: proc_head.clone(),
        scope_module: ctx.current_declared.module_key.clone(),
        scope_container_id: container_id,
        locals: HashMap::new(),
        local_type_syntaxes: HashMap::new(),
        give_type: None,
        loop_path: Vec::new(),
        arg_displays: Vec::new(),
        arg_keys: Vec::new(),
        call_span: span,
    };
    let mut arg_effects = Vec::new();
    let call_args = evaluate_comptime_arguments(args, &mut vm, &mut frame, &mut arg_effects)?;
    ctx.requests.extend(vm_effects_to_requests(arg_effects));
    Some(call_args)
}

fn collect_comptime_call(
    callee: &[String],
    container_id: ContainerId,
    args: &[syntax::ExprSyntax],
    span: Span,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) {
    let arg_displays: Vec<_> = args.iter().map(format_comptime_arg_syntax).collect();
    let callee_display = callee.join(".");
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

    let Some(call_args) = evaluate_call_arguments(target.proc_head, container_id, args, span, ctx)
    else {
        ctx.diagnostics
            .push(Diagnostic::comptime_arguments_could_not_resolve(
                requested_display,
                Some(span),
            ));
        return;
    };
    let display = comptime_instantiation_display(target.proc_head, &arg_displays);
    let Some(arg_keys) = identity::argument_keys(&call_args) else {
        ctx.diagnostics.push(Diagnostic::compile_error(
            "compile-time argument has no evaluated value identity",
            Some(span),
        ));
        return;
    };
    let call = ComptimeCall {
        declared: target.declared,
        proc_syntax: target.proc_syntax,
        proc_head: target.proc_head,
        lowered_body: &target.lowered_body,
        caller_module_key: ctx.current_declared.module_key.clone(),
        args: call_args,
        arg_keys,
        arg_type_syntaxes: vec![None; args.len()],
        arg_displays,
        call_span: span,
    };
    let path = public_comptime_type_path(&call);
    if ctx.seen_instantiations.contains(&path) || ctx.seen_instantiations.has_failed(&path) {
        return;
    }
    let reported = ctx.diagnostics.len();
    let Some(eval_result) = evaluate_comptime_call(
        &call,
        ctx.module_envs,
        ctx.seen_instantiations,
        ctx.next_decl_id,
        ctx.next_container_id,
        ctx.diagnostics,
    ) else {
        ctx.seen_instantiations.record_failure(path);
        // The evaluation's own located diagnostics already explain a failure.
        if !ctx.diagnostics[reported..]
            .iter()
            .any(|diagnostic| diagnostic.severity == ysa_diagnostics::Severity::Error)
        {
            ctx.diagnostics
                .push(Diagnostic::comptime_proc_could_not_evaluate(
                    display,
                    Some(span),
                ));
        }
        return;
    };
    let ComptimeVmResult { value, effects } = eval_result;
    if matches!(
        value,
        ComptimeValue::Type(Type::Aggregate(_) | Type::Module(_))
    ) {
        ctx.requests.extend(vm_effects_to_requests(effects));
        return;
    }
    ctx.diagnostics
        .push(Diagnostic::comptime_proc_return_type_required(
            display,
            display_comptime_value(&value),
            Some(span),
        ));
}

fn evaluate_comptime_arguments(
    args: &[syntax::ExprSyntax],
    vm: &mut ComptimeVm<'_, '_>,
    frame: &mut ComptimeFrame,
    effects: &mut Vec<VmEffect>,
) -> Option<Vec<ComptimeValue>> {
    args.iter()
        .map(|arg| {
            let ir = lower_comptime_expr(arg)?;
            vm.eval_expr(&ir, frame, effects).ok()
        })
        .collect()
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
    let public_canonical_path = public_comptime_type_path(call);
    let mut vm = ComptimeVm::new(
        module_envs,
        &call.caller_module_key,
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
                identity: origin_comptime_type_path(call),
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
        if let Some(instantiation) = vm.seen_instantiations.get(&public_canonical_path) {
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
            public_canonical_path.clone(),
            ComptimeInstantiation {
                decl_id,
                container_id,
            },
        );
    }
    Some(result)
}

fn comptime_result_frame(call: &ComptimeCall<'_>) -> ComptimeFrame {
    ComptimeFrame {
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
        local_type_syntaxes: HashMap::new(),
        give_type: None,
        loop_path: Vec::new(),
        arg_displays: call.arg_displays.clone(),
        arg_keys: call.arg_keys.clone(),
        call_span: call.call_span,
    }
}

/// The frame for compile-time code written directly in a module or container
/// scope, such as a link directive or a constant's initializer.
fn scope_frame(module_key: &ModuleKey, container_id: ContainerId, span: Span) -> ComptimeFrame {
    let mut interner = SymbolInterner::new();
    ComptimeFrame {
        proc_head: ProcHead {
            decl_id: DeclId(u32::MAX),
            origin_decl_id: None,
            container_id,
            canonical_path: CanonicalPath::new(module_key.clone()),
            source_name: interner.name("<module>", Span::new(0, 0)),
            name: "<module>".into(),
            visibility: Visibility::Private,
            note: None,
            comptime: true,
            params: ProcParams::new(),
            return_type: Type::Unit,
        },
        scope_module: module_key.clone(),
        scope_container_id: container_id,
        locals: HashMap::new(),
        local_type_syntaxes: HashMap::new(),
        give_type: None,
        loop_path: Vec::new(),
        arg_displays: Vec::new(),
        arg_keys: Vec::new(),
        call_span: span,
    }
}

/// Public collect registration requests with modules semantic operation.
pub fn collect_registration_requests_with_modules<'a>(
    current: ComptimeModuleInput<'_>,
    imported: impl IntoIterator<Item = ComptimeModuleInput<'a>>,
    roots: &ModuleRoots,
) -> RequestCollectionResult {
    let mut requests = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(current.declared);
    let mut next_container_id = next_generated_container_id(current.declared);
    let mut seen_instantiations = ComptimeInstantiations::default();
    let mut module_envs = ComptimeModuleEnvs::default();

    module_envs.insert(
        current.declared.module_key.clone(),
        build_comptime_module_env(current, roots, &mut diagnostics),
    );
    for input in imported {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, roots, &mut diagnostics),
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
    roots: &ModuleRoots,
) -> RequestCollectionResult {
    collect_registration_requests_with_modules(
        ComptimeModuleInput { module, declared },
        std::iter::empty(),
        roots,
    )
}

/// Public collect registration requests for proc with modules semantic operation.
pub fn collect_registration_requests_for_proc_with_modules<'a>(
    syntax: &syntax::ProcSyntax,
    head: &ProcHead,
    current: ComptimeModuleInput<'_>,
    imported: impl IntoIterator<Item = ComptimeModuleInput<'a>>,
    roots: &ModuleRoots,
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
            roots,
            &mut diagnostics,
        ),
    );
    for input in imported {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, roots, &mut diagnostics),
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
    roots: &ModuleRoots,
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
            build_comptime_module_env(input, roots, &mut diagnostics),
        );
    }

    let mut vm = ComptimeVm::new(
        &module_envs,
        &current.declared.module_key,
        &mut seen_instantiations,
        &mut next_decl_id,
        &mut next_container_id,
        &mut diagnostics,
    );

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        let mut frame = scope_frame(
            &input.declared.module_key,
            input.declared.root_container,
            Span::new(0, 0),
        );
        let mut effects = Vec::new();
        for item in &input.module.items {
            let syntax::ItemSyntax::Directive(directive) = item else {
                continue;
            };
            let Some(resolved) =
                vm.collect_link_directives(&directive.expr, &mut frame, &mut effects)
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

/// A directly evaluated comptime entry procedure.
pub struct DirectComptimeEvaluation {
    /// The procedure result, absent when evaluation failed.
    pub value: Option<ComptimeValue>,
    /// Diagnostics produced while evaluating.
    pub diagnostics: Vec<Diagnostic>,
}

/// Evaluates one comptime procedure with direct `ComptimeValue` arguments.
///
/// The procedure must be a `comptime proc`; its parameters receive the supplied
/// values by position. Module environments cover the declaring module and every
/// imported module whose members the procedure may reference.
pub fn evaluate_comptime_proc_with_modules(
    current: ComptimeModuleInput<'_>,
    imported: &[ComptimeModuleInput<'_>],
    roots: &ModuleRoots,
    proc_syntax: &syntax::ProcSyntax,
    proc_head: &ProcHead,
    args: Vec<ComptimeValue>,
) -> DirectComptimeEvaluation {
    let mut diagnostics = Vec::new();
    if !proc_head.comptime || proc_head.params.len() != args.len() {
        return DirectComptimeEvaluation {
            value: None,
            diagnostics: vec![Diagnostic::comptime_proc_could_not_evaluate(
                proc_head.name.as_ref(),
                Some(proc_head.source_name.span),
            )],
        };
    }
    let mut next_decl_id = next_generated_decl_id(current.declared);
    let mut next_container_id = next_generated_container_id(current.declared);
    let mut seen_instantiations = ComptimeInstantiations::default();
    let mut module_envs = ComptimeModuleEnvs::default();

    for input in std::iter::once(current).chain(imported.iter().copied()) {
        module_envs.insert(
            input.declared.module_key.clone(),
            build_comptime_module_env(input, roots, &mut diagnostics),
        );
    }

    let mut vm = ComptimeVm::new(
        &module_envs,
        &current.declared.module_key,
        &mut seen_instantiations,
        &mut next_decl_id,
        &mut next_container_id,
        &mut diagnostics,
    );

    // Direct entries may contain generated syntax distinct from the environment's definition.
    let lowered_body = std::sync::OnceLock::new();
    let Some(arg_keys) = identity::argument_keys(&args) else {
        diagnostics.push(Diagnostic::compile_error(
            "compile-time argument has no evaluated value identity",
            Some(proc_head.source_name.span),
        ));
        return DirectComptimeEvaluation {
            value: None,
            diagnostics,
        };
    };
    let call = ComptimeCall {
        declared: current.declared,
        proc_syntax,
        proc_head,
        lowered_body: &lowered_body,
        caller_module_key: current.declared.module_key.clone(),
        arg_type_syntaxes: vec![None; args.len()],
        arg_displays: args.iter().map(display_comptime_value).collect(),
        arg_keys,
        args,
        call_span: proc_head.source_name.span,
    };
    let value = vm
        .execute_proc(&call)
        .map(|result: ComptimeVmResult| result.value);
    if value.is_none() && diagnostics.is_empty() {
        diagnostics.push(Diagnostic::comptime_proc_could_not_evaluate(
            proc_head.name.as_ref(),
            Some(proc_head.source_name.span),
        ));
    }
    DirectComptimeEvaluation { value, diagnostics }
}
