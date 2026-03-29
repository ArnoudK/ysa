use std::{collections::HashMap, sync::Arc};

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax as syntax;

use crate::{
    decls::collect_proc_syntaxes,
    elaboration::{next_generated_container_id, next_generated_decl_id},
    typecheck::syntax_expr_span,
    *,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeValue {
    Type(Type),
    Int(i64),
    Bool(bool),
    String(String),
    StructLiteral(Vec<FieldDecl>, Span),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeCall<'a> {
    proc_syntax: &'a syntax::ProcSyntax,
    proc_head: &'a ProcHead,
    args: Vec<ComptimeValue>,
    arg_displays: Vec<String>,
    call_span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeStmtIr {
    Bind { name: String, value: ComptimeExprIr },
    Return(ComptimeExprIr),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeExprIr {
    Int(i64),
    Bool(bool),
    String(String),
    Name(String),
    StructType {
        fields: Vec<ComptimeFieldIr>,
        span: Span,
    },
    Call {
        callee: String,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    Neg(Box<ComptimeExprIr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeFieldIr {
    name: String,
    definition_span: Span,
    ty: ComptimeTypeIr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ComptimeTypeIr {
    Named(String),
    Call {
        callee: String,
        args: Vec<ComptimeExprIr>,
        span: Span,
    },
    Slice(Box<ComptimeTypeIr>),
    Option(Box<ComptimeTypeIr>),
    ErrorUnion(Box<ComptimeTypeIr>, Box<ComptimeTypeIr>),
    Pointer(Box<ComptimeTypeIr>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ComptimeFrame<'a> {
    proc_head: &'a ProcHead,
    locals: HashMap<String, ComptimeValue>,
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
    declared: &'a DeclaredModule,
    comptime_procs: &'a [(&'a syntax::ProcSyntax, &'a ProcHead)],
    seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
    next_decl_id: &'b mut u32,
    next_container_id: &'b mut u32,
    diagnostics: &'b mut Vec<Diagnostic>,
}

struct ComptimeCollectionCtx<'a, 'b> {
    declared: &'a DeclaredModule,
    comptime_procs: &'a [(&'a syntax::ProcSyntax, &'a ProcHead)],
    seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
    next_decl_id: &'b mut u32,
    next_container_id: &'b mut u32,
    requests: &'b mut Vec<RegistrationRequest>,
    diagnostics: &'b mut Vec<Diagnostic>,
}

struct RegistrationRequestCollector<'a, 'b> {
    ctx: &'a mut ComptimeCollectionCtx<'a, 'b>,
}

pub fn collect_registration_requests(
    module: &syntax::ModuleSyntax,
    declared: &DeclaredModule,
) -> RequestCollectionResult {
    let mut requests = Vec::new();
    let mut diagnostics = Vec::new();
    let mut next_decl_id = next_generated_decl_id(declared);
    let mut next_container_id = next_generated_container_id(declared);
    let proc_syntaxes = collect_proc_syntaxes(module);
    let proc_heads = declared
        .source_heads
        .iter()
        .filter_map(|head| match head {
            DeclHead::Proc(head) => Some(head),
            DeclHead::Struct(_) => None,
        })
        .collect::<Vec<_>>();
    let comptime_procs = proc_syntaxes
        .iter()
        .zip(proc_heads.iter().copied())
        .filter_map(|(proc_syntax, proc_head)| {
            (proc_head.comptime && matches!(proc_head.return_type, Type::Type))
                .then_some((*proc_syntax, proc_head))
        })
        .collect::<Vec<_>>();
    let mut seen_instantiations = HashMap::new();
    let mut ctx = ComptimeCollectionCtx {
        declared,
        comptime_procs: &comptime_procs,
        seen_instantiations: &mut seen_instantiations,
        next_decl_id: &mut next_decl_id,
        next_container_id: &mut next_container_id,
        requests: &mut requests,
        diagnostics: &mut diagnostics,
    };
    RegistrationRequestCollector::new(&mut ctx).collect_module(module);

    RequestCollectionResult {
        requests,
        diagnostics,
    }
}

fn collect_comptime_call(
    callee: &str,
    args: &[syntax::ExprSyntax],
    span: Span,
    display: String,
    ctx: &mut ComptimeCollectionCtx<'_, '_>,
) {
    let Some((proc_syntax, proc_head)) = ctx
        .comptime_procs
        .iter()
        .find(|(_, proc_head)| proc_head.name == callee)
        .copied()
    else {
        ctx.diagnostics.push(Diagnostic::error(
            format!("unknown comptime proc `{callee}`"),
            Some(span),
        ));
        return;
    };

    if ctx.seen_instantiations.contains_key(&display) {
        return;
    }

    let mut vm = ComptimeVm::new(
        ctx.declared,
        ctx.comptime_procs,
        ctx.seen_instantiations,
        ctx.next_decl_id,
        ctx.next_container_id,
        ctx.diagnostics,
    );
    let frame = ComptimeFrame {
        proc_head,
        locals: HashMap::new(),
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
            format!("could not resolve comptime arguments for `{display}`"),
            Some(span),
        ));
        return;
    };
    ctx.requests.extend(vm_effects_to_requests(arg_effects));
    let call = ComptimeCall {
        proc_syntax,
        proc_head,
        args: call_args,
        arg_displays: args.iter().map(format_comptime_arg_syntax).collect(),
        call_span: span,
    };
    let Some(eval_result) = evaluate_comptime_call(
        &call,
        ctx.declared,
        ctx.comptime_procs,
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
    let generated_fields = |result_name: &str| {
        effects.iter().find_map(|effect| match effect {
            VmEffect::Register(RegistrationRequest::Struct { head, .. })
                if head.name == result_name =>
            {
                Some(head.fields.as_slice())
            }
            _ => None,
        })
    };
    let fields = match value {
        ComptimeValue::StructLiteral(fields, _) => fields,
        ComptimeValue::Type(Type::Aggregate(result_name)) => {
            let Some(fields) = generated_fields(&result_name.name) else {
                ctx.diagnostics.push(Diagnostic::error(
                    format!(
                        "comptime proc `{display}` returned generated type `{}` without a matching struct registration",
                        result_name.name
                    ),
                    Some(span),
                ));
                return;
            };
            fields.to_vec()
        }
        ref other => {
            ctx.diagnostics.push(Diagnostic::error(
                format!(
                    "comptime proc `{display}` returned `{}` where a struct type was required",
                    display_comptime_value(other)
                ),
                Some(span),
            ));
            return;
        }
    };
    ctx.requests.extend(vm_effects_to_requests(effects));
    let decl_id = DeclId(*ctx.next_decl_id);
    *ctx.next_decl_id += 1;
    let container_id = ContainerId(*ctx.next_container_id);
    *ctx.next_container_id += 1;
    ctx.seen_instantiations
        .insert(display.clone(), (decl_id, container_id));
    let canonical_path = proc_head
        .canonical_path
        .with_instantiation(call.arg_displays.join(","));
    ctx.requests.push(RegistrationRequest::Struct {
        head: StructDecl {
            decl_id,
            container_id,
            parent_container_id: ctx.declared.root_container,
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
            name: Some(display),
            decl_id: Some(decl_id),
            parent_container_id: Some(ctx.declared.root_container),
            canonical_path,
            members: Vec::new(),
        },
        provenance: call_provenance(&call, ctx.declared),
    });
}

fn evaluate_comptime_call(
    call: &ComptimeCall<'_>,
    declared: &DeclaredModule,
    comptime_procs: &[(&syntax::ProcSyntax, &ProcHead)],
    seen_instantiations: &mut HashMap<String, (DeclId, ContainerId)>,
    next_decl_id: &mut u32,
    next_container_id: &mut u32,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<ComptimeVmResult> {
    let mut vm = ComptimeVm::new(
        declared,
        comptime_procs,
        seen_instantiations,
        next_decl_id,
        next_container_id,
        diagnostics,
    );
    vm.execute_call(call)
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
        syntax::StmtSyntax::Return(Some(expr)) => {
            Some(ComptimeStmtIr::Return(lower_comptime_expr(expr)?))
        }
        syntax::StmtSyntax::Return(None)
        | syntax::StmtSyntax::Give(_)
        | syntax::StmtSyntax::Assign(_)
        | syntax::StmtSyntax::Match(_)
        | syntax::StmtSyntax::For(_)
        | syntax::StmtSyntax::While(_)
        | syntax::StmtSyntax::Expr(_) => None,
    }
}

fn lower_comptime_expr(expr: &syntax::ExprSyntax) -> Option<ComptimeExprIr> {
    match expr {
        syntax::ExprSyntax::Int(value, _) => Some(ComptimeExprIr::Int(*value)),
        syntax::ExprSyntax::Bool(value, _) => Some(ComptimeExprIr::Bool(*value)),
        syntax::ExprSyntax::String(value, _) => Some(ComptimeExprIr::String(value.clone())),
        syntax::ExprSyntax::Name(name) => Some(ComptimeExprIr::Name(name.name.clone())),
        syntax::ExprSyntax::StructType(fields, span) => Some(ComptimeExprIr::StructType {
            fields: fields
                .iter()
                .map(|field| {
                    Some(ComptimeFieldIr {
                        name: field.name.clone(),
                        definition_span: field.name_span,
                        ty: lower_comptime_type(&field.ty)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::ExprSyntax::Call(callee, args) => {
            let syntax::ExprSyntax::Name(name) = callee.as_ref() else {
                return None;
            };
            Some(ComptimeExprIr::Call {
                callee: name.name.clone(),
                args: args
                    .iter()
                    .map(lower_comptime_expr)
                    .collect::<Option<Vec<_>>>()?,
                span: syntax_expr_span(expr),
            })
        }
        syntax::ExprSyntax::Neg(expr, _) => {
            Some(ComptimeExprIr::Neg(Box::new(lower_comptime_expr(expr)?)))
        }
        syntax::ExprSyntax::StructValue(_, _, _)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::AddressOf(_, _)
        | syntax::ExprSyntax::Deref(_, _)
        | syntax::ExprSyntax::Field(_, _)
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
        syntax::TypeSyntax::Call {
            callee, args, span, ..
        } => Some(ComptimeTypeIr::Call {
            callee: callee.clone(),
            args: args
                .iter()
                .map(lower_comptime_expr)
                .collect::<Option<Vec<_>>>()?,
            span: *span,
        }),
        syntax::TypeSyntax::Slice { element, .. } => Some(ComptimeTypeIr::Slice(Box::new(
            lower_comptime_type(element)?,
        ))),
        syntax::TypeSyntax::Option { inner, .. } => Some(ComptimeTypeIr::Option(Box::new(
            lower_comptime_type(inner)?,
        ))),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => Some(ComptimeTypeIr::ErrorUnion(
            Box::new(lower_comptime_type(error)?),
            Box::new(lower_comptime_type(payload)?),
        )),
        syntax::TypeSyntax::Pointer { pointee, .. } => Some(ComptimeTypeIr::Pointer(Box::new(
            lower_comptime_type(pointee)?,
        ))),
    }
}

impl<'a, 'b> ComptimeVm<'a, 'b> {
    fn new(
        declared: &'a DeclaredModule,
        comptime_procs: &'a [(&'a syntax::ProcSyntax, &'a ProcHead)],
        seen_instantiations: &'b mut HashMap<String, (DeclId, ContainerId)>,
        next_decl_id: &'b mut u32,
        next_container_id: &'b mut u32,
        diagnostics: &'b mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            declared,
            comptime_procs,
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
            proc_head: call.proc_head,
            locals: call
                .proc_head
                .params
                .iter()
                .zip(call.args.iter())
                .map(|(param, arg)| (param.binding.name.clone(), arg.clone()))
                .collect(),
            arg_displays: call.arg_displays.clone(),
            call_span: call.call_span,
        };
        let mut result = None;
        let mut effects = Vec::new();

        for statement in &body {
            match statement {
                ComptimeStmtIr::Bind { name, value } => {
                    let value = self.eval_expr(value, &frame, &mut effects)?;
                    let value = match value {
                        ComptimeValue::StructLiteral(fields, span) => self
                            .instantiate_struct_literal(
                                self.local_struct_display(&frame, name),
                                fields,
                                span,
                                frame
                                    .proc_head
                                    .canonical_path
                                    .child(name)
                                    .with_instantiation(frame.arg_displays.join(",")),
                                self.call_provenance(&frame),
                                &mut effects,
                            ),
                        other => other,
                    };
                    frame.locals.insert(name.clone(), value);
                }
                ComptimeStmtIr::Return(expr) => {
                    result = Some(self.eval_expr(expr, &frame, &mut effects)?);
                    break;
                }
            }
        }

        Some(ComptimeVmResult {
            value: result?,
            effects,
        })
    }

    fn eval_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame<'a>,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match expr {
            ComptimeExprIr::Int(value) => Some(ComptimeValue::Int(*value)),
            ComptimeExprIr::Bool(value) => Some(ComptimeValue::Bool(*value)),
            ComptimeExprIr::String(value) => Some(ComptimeValue::String(value.clone())),
            ComptimeExprIr::Name(name) => frame
                .locals
                .get(name)
                .cloned()
                .or_else(|| resolve_named_comptime_value(name, self.declared)),
            ComptimeExprIr::StructType { fields, span } => Some(ComptimeValue::StructLiteral(
                fields
                    .iter()
                    .map(|field| {
                        Some(FieldDecl {
                            name: field.name.clone(),
                            definition_span: field.definition_span,
                            ty: self.lower_type_in_frame(&field.ty, frame, effects)?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
                *span,
            )),
            ComptimeExprIr::Call { callee, args, span } => {
                let (target_syntax, target_head) = self
                    .comptime_procs
                    .iter()
                    .find(|(_, head)| head.name == *callee)
                    .copied()?;
                let call_args = args
                    .iter()
                    .map(|arg| self.eval_expr(arg, frame, effects))
                    .collect::<Option<Vec<_>>>()?;
                let arg_displays = call_args
                    .iter()
                    .map(display_comptime_value)
                    .collect::<Vec<_>>();
                let call = ComptimeCall {
                    proc_syntax: target_syntax,
                    proc_head: target_head,
                    args: call_args,
                    arg_displays,
                    call_span: *span,
                };
                let mut eval_result = self.execute_call(&call)?;
                effects.append(&mut eval_result.effects);
                let display = format!(
                    "{}({})",
                    callee,
                    call.arg_displays
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                match eval_result.value {
                    ComptimeValue::StructLiteral(fields, span) => Some(
                        self.instantiate_struct_literal(
                            display,
                            fields,
                            span,
                            call.proc_head
                                .canonical_path
                                .with_instantiation(call.arg_displays.join(",")),
                            self.call_provenance_from_call(&call),
                            effects,
                        ),
                    ),
                    other => Some(other),
                }
            }
            ComptimeExprIr::Neg(inner) => match self.eval_expr(inner, frame, effects)? {
                ComptimeValue::Int(value) => Some(ComptimeValue::Int(-value)),
                _ => None,
            },
        }
    }

    fn lower_type_in_frame(
        &mut self,
        ty: &ComptimeTypeIr,
        frame: &ComptimeFrame<'a>,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        match ty {
            ComptimeTypeIr::Named(name) if frame.locals.contains_key(name) => {
                match frame.locals.get(name)? {
                    ComptimeValue::Type(ty) => Some(ty.clone()),
                    ComptimeValue::StructLiteral(_, _) => {
                        Some(Type::Aggregate(AggregateType::unresolved(name.clone())))
                    }
                    ComptimeValue::Int(_) | ComptimeValue::Bool(_) | ComptimeValue::String(_) => {
                        None
                    }
                }
            }
            ComptimeTypeIr::Call { callee, args, span } => {
                let Some((target_syntax, target_head)) = self
                    .comptime_procs
                    .iter()
                    .find(|(_, head)| head.name == *callee)
                    .copied()
                else {
                    self.diagnostics.push(Diagnostic::error(
                        format!("unknown comptime proc `{callee}`"),
                        Some(*span),
                    ));
                    return None;
                };
                let resolved_args = args
                    .iter()
                    .map(|arg| self.eval_expr(arg, frame, effects))
                    .collect::<Option<Vec<_>>>()?;
                let arg_displays = resolved_args
                    .iter()
                    .map(display_comptime_value)
                    .collect::<Vec<_>>();
                let display = format!("{}({})", callee, arg_displays.join(", "));
                let call = ComptimeCall {
                    proc_syntax: target_syntax,
                    proc_head: target_head,
                    args: resolved_args,
                    arg_displays,
                    call_span: *span,
                };
                let mut eval_result = self.execute_call(&call)?;
                effects.append(&mut eval_result.effects);
                match eval_result.value {
                    ComptimeValue::Type(ty) => Some(ty),
                    ComptimeValue::StructLiteral(_, _) => {
                        Some(Type::Aggregate(AggregateType::unresolved(display)))
                    }
                    ComptimeValue::Int(_) | ComptimeValue::Bool(_) | ComptimeValue::String(_) => {
                        None
                    }
                }
            }
            ComptimeTypeIr::Slice(element) => Some(Type::Slice(Arc::new(
                self.lower_type_in_frame(element, frame, effects)?,
            ))),
            ComptimeTypeIr::Option(inner) => Some(Type::Option(Arc::new(
                self.lower_type_in_frame(inner, frame, effects)?,
            ))),
            ComptimeTypeIr::ErrorUnion(error, payload) => Some(Type::ErrorUnion {
                error: Arc::new(self.lower_type_in_frame(error, frame, effects)?),
                payload: Arc::new(self.lower_type_in_frame(payload, frame, effects)?),
            }),
            ComptimeTypeIr::Pointer(pointee) => Some(Type::Pointer {
                pointee: Arc::new(self.lower_type_in_frame(pointee, frame, effects)?),
                mutable: false,
            }),
            ComptimeTypeIr::Named(name) => builtin_named_comptime_value(name)
                .and_then(|value| match value {
                    ComptimeValue::Type(ty) => Some(ty),
                    _ => None,
                })
                .or_else(|| Some(Type::Aggregate(AggregateType::unresolved(name.clone())))),
        }
    }

    fn instantiate_struct_literal(
        &mut self,
        display: String,
        fields: Vec<FieldDecl>,
        span: Span,
        canonical_path: CanonicalPath,
        provenance: Provenance,
        effects: &mut Vec<VmEffect>,
    ) -> ComptimeValue {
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
                    parent_container_id: self.declared.root_container,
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
                    parent_container_id: Some(self.declared.root_container),
                    canonical_path,
                    members: Vec::new(),
                },
                provenance,
            }));
        }
        ComptimeValue::Type(Type::Aggregate(AggregateType::unresolved(display)))
    }

    fn local_struct_display(&self, frame: &ComptimeFrame<'a>, binding_name: &str) -> String {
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

    fn call_provenance(&self, frame: &ComptimeFrame<'a>) -> Provenance {
        Provenance {
            origin_module_key: self.declared.module_key.clone(),
            origin_span: frame.call_span,
            origin_decl_id: Some(frame.proc_head.decl_id),
            origin_container_id: Some(frame.proc_head.container_id),
            instantiation_key: Some(InstantiationKey(frame.arg_displays.join(","))),
        }
    }

    fn call_provenance_from_call(&self, call: &ComptimeCall<'a>) -> Provenance {
        Provenance {
            origin_module_key: self.declared.module_key.clone(),
            origin_span: call.call_span,
            origin_decl_id: Some(call.proc_head.decl_id),
            origin_container_id: Some(call.proc_head.container_id),
            instantiation_key: Some(InstantiationKey(call.arg_displays.join(","))),
        }
    }
}

fn display_comptime_value(value: &ComptimeValue) -> String {
    match value {
        ComptimeValue::Type(ty) => ty.display(),
        ComptimeValue::Int(value) => value.to_string(),
        ComptimeValue::Bool(value) => value.to_string(),
        ComptimeValue::String(value) => format!("{value:?}"),
        ComptimeValue::StructLiteral(_, span) => format!("<anonymous-struct@{}>", span.start),
    }
}

fn vm_effects_to_requests(effects: Vec<VmEffect>) -> Vec<RegistrationRequest> {
    effects
        .into_iter()
        .map(|effect| match effect {
            VmEffect::Register(request) => request,
        })
        .collect()
}

fn call_provenance(call: &ComptimeCall<'_>, declared: &DeclaredModule) -> Provenance {
    Provenance {
        origin_module_key: declared.module_key.clone(),
        origin_span: call.call_span,
        origin_decl_id: Some(call.proc_head.decl_id),
        origin_container_id: Some(call.proc_head.container_id),
        instantiation_key: Some(InstantiationKey(call.arg_displays.join(","))),
    }
}

pub(crate) fn format_comptime_arg_syntax(expr: &syntax::ExprSyntax) -> String {
    match expr {
        syntax::ExprSyntax::Int(value, _) => value.to_string(),
        syntax::ExprSyntax::Bool(value, _) => value.to_string(),
        syntax::ExprSyntax::String(value, _) => format!("{value:?}"),
        syntax::ExprSyntax::Name(name) => name.name.clone(),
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
        syntax::ExprSyntax::Binary(lhs, op, rhs, _) => format!(
            "{} {} {}",
            format_comptime_arg_syntax(lhs),
            match op {
                syntax::BinaryOpSyntax::Add => "+",
                syntax::BinaryOpSyntax::Sub => "-",
                syntax::BinaryOpSyntax::Mul => "*",
                syntax::BinaryOpSyntax::Div => "/",
                syntax::BinaryOpSyntax::Rem => "%",
                syntax::BinaryOpSyntax::AddWrap => "+%",
                syntax::BinaryOpSyntax::SubWrap => "-%",
                syntax::BinaryOpSyntax::MulWrap => "*%",
                syntax::BinaryOpSyntax::BitAnd => "bAnd",
                syntax::BinaryOpSyntax::BitOr => "bOr",
                syntax::BinaryOpSyntax::BitXor => "bXor",
                syntax::BinaryOpSyntax::BitShl => "bShl",
                syntax::BinaryOpSyntax::BitShr => "bShr",
            },
            format_comptime_arg_syntax(rhs)
        ),
        syntax::ExprSyntax::StructType(fields, _) => format!(
            "struct {{ {} }}",
            fields
                .iter()
                .map(|field| format!("{}: {}", field.name, format_type_syntax(&field.ty)))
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
                name: item.name.clone(),
            })))
        }
        DeclHead::Proc(_) | DeclHead::Struct(_) => None,
    })
}

fn builtin_named_comptime_value(name: &str) -> Option<ComptimeValue> {
    Some(ComptimeValue::Type(match name {
        "type" => Type::Type,
        "bool" => Type::Bool,
        "i8" => Type::I8,
        "i16" => Type::I16,
        "i32" => Type::I32,
        "i64" => Type::I64,
        "u8" => Type::U8,
        "u16" => Type::U16,
        "u32" => Type::U32,
        "u64" => Type::U64,
        "isize" => Type::Isize,
        "usize" => Type::Usize,
        "f32" => Type::F32,
        "f64" => Type::F64,
        "string" => Type::String,
        "void" => Type::Unit,
        _ => return None,
    }))
}

impl<'a, 'b> RegistrationRequestCollector<'a, 'b> {
    fn new(ctx: &'a mut ComptimeCollectionCtx<'a, 'b>) -> Self {
        Self { ctx }
    }

    fn collect_module(&mut self, module: &syntax::ModuleSyntax) {
        self.collect_items(&module.items);
    }

    fn collect_items(&mut self, items: &[syntax::ItemSyntax]) {
        for item in items {
            self.collect_item(item);
        }
    }

    fn collect_item(&mut self, item: &syntax::ItemSyntax) {
        match item {
            syntax::ItemSyntax::Struct(item) => self.collect_struct(item),
            syntax::ItemSyntax::Tag(_) | syntax::ItemSyntax::Error(_) => {}
            syntax::ItemSyntax::Proc(proc) => self.collect_proc(proc),
        }
    }

    fn collect_struct(&mut self, item: &syntax::StructSyntax) {
        for member in &item.members {
            match member {
                syntax::StructMemberSyntax::Field(field) => self.collect_type(&field.ty),
                syntax::StructMemberSyntax::Item(item) => self.collect_item(item),
            }
        }
    }

    fn collect_proc(&mut self, proc: &syntax::ProcSyntax) {
        for param in &proc.params {
            self.collect_type(&param.ty);
        }
        if let Some(return_type) = &proc.return_type {
            self.collect_type(return_type);
        }
        for statement in &proc.body.statements {
            match statement {
                syntax::StmtSyntax::Binding(binding) => {
                    if let Some(ty) = &binding.ty {
                        self.collect_type(ty);
                    }
                }
                syntax::StmtSyntax::Match(match_stmt) => self.collect_expr(&match_stmt.value),
                syntax::StmtSyntax::For(for_stmt) => match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => self.collect_expr(expr),
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        self.collect_expr(start);
                        self.collect_expr(end);
                    }
                },
                syntax::StmtSyntax::Assign(_)
                | syntax::StmtSyntax::Give(_)
                | syntax::StmtSyntax::While(_)
                | syntax::StmtSyntax::Return(_)
                | syntax::StmtSyntax::Expr(_) => {}
            }
        }
    }

    fn collect_type(&mut self, ty: &syntax::TypeSyntax) {
        match ty {
            syntax::TypeSyntax::Call {
                callee, args, span, ..
            } => {
                for arg in args {
                    self.collect_expr(arg);
                }
                collect_comptime_call(callee, args, *span, format_type_syntax(ty), self.ctx);
            }
            syntax::TypeSyntax::Slice { element, .. } => self.collect_type(element),
            syntax::TypeSyntax::Option { inner, .. } => self.collect_type(inner),
            syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
                self.collect_type(error);
                self.collect_type(payload);
            }
            syntax::TypeSyntax::Pointer { pointee, .. } => self.collect_type(pointee),
            syntax::TypeSyntax::Named { .. } => {}
        }
    }

    fn collect_expr(&mut self, expr: &syntax::ExprSyntax) {
        match expr {
            syntax::ExprSyntax::StructType(fields, _) => {
                for field in fields {
                    self.collect_type(&field.ty);
                }
            }
            syntax::ExprSyntax::StructValue(ty, fields, _) => {
                self.collect_type(ty);
                for field in fields {
                    self.collect_expr(&field.value);
                }
            }
            syntax::ExprSyntax::Call(callee, args) => {
                for arg in args {
                    self.collect_expr(arg);
                }
                if let syntax::ExprSyntax::Name(name) = callee.as_ref() {
                    collect_comptime_call(
                        &name.name,
                        args,
                        syntax_expr_span(expr),
                        format!(
                            "{}({})",
                            name.name,
                            args.iter()
                                .map(format_comptime_arg_syntax)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        self.ctx,
                    );
                }
            }
            syntax::ExprSyntax::TagValue(callee, value, _) => {
                self.collect_expr(callee);
                if let Some(value) = value {
                    self.collect_expr(value);
                }
            }
            syntax::ExprSyntax::Try(inner, _) => self.collect_expr(inner),
            syntax::ExprSyntax::OrElse(inner, fallback, _) => {
                self.collect_expr(inner);
                self.collect_expr(fallback);
            }
            syntax::ExprSyntax::Catch {
                expr,
                binding: _,
                block,
                ..
            } => {
                self.collect_expr(expr);
                for statement in &block.statements {
                    if let syntax::StmtSyntax::Give(value) = statement {
                        self.collect_expr(value);
                    }
                }
            }
            syntax::ExprSyntax::AddressOf(inner, _)
            | syntax::ExprSyntax::Deref(inner, _)
            | syntax::ExprSyntax::Field(inner, _) => self.collect_expr(inner),
            syntax::ExprSyntax::Neg(inner, _) => self.collect_expr(inner),
            syntax::ExprSyntax::Binary(lhs, _, rhs, _) => {
                self.collect_expr(lhs);
                self.collect_expr(rhs);
            }
            syntax::ExprSyntax::Int(_, _)
            | syntax::ExprSyntax::Bool(_, _)
            | syntax::ExprSyntax::String(_, _)
            | syntax::ExprSyntax::Name(_)
            | syntax::ExprSyntax::Builtin(_) => {}
        }
    }
}
