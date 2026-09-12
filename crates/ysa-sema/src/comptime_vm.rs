// Comptime VM implementation (execution, frames, eval_expr, execute_block)

use std::collections::HashMap;

use crate::MatchPattern;

use super::{
    AggregateKind, AggregateType, AllocatorKind, Arc, Binding, CanonicalPath, ComptimeCall,
    ComptimeExprIr, ComptimeFrame, ComptimeInstantiation, ComptimeInstantiations,
    ComptimeModuleEnvs, ComptimeStmtIr, ComptimeStructMemberIr, ComptimeTypeIr, ComptimeValue,
    ComptimeVm, ComptimeVmResult, ConstHead, Container, ContainerId, ContainerKind, DeclId,
    Diagnostic, FieldDecl, InstantiationKey, LinkDirective, LinkDirectiveKind, ParamMode, ProcHead,
    ProcParam, ProcTypeParam, ProtocolConstraints, Provenance, RegistrationRequest, Span,
    StructDecl, SymbolInterner, Type, Visibility, VmEffect, builtin_named_comptime_value,
    comptime_arg_display_in_frame, comptime_instantiation_display, comptime_proc_param_mode,
    comptime_tag_name, comptime_value_from_semantic_value, display_comptime_value,
    display_string_segments, instantiate_const_syntax, instantiate_proc_syntax,
    lower_comptime_body, lower_comptime_expr, lower_comptime_type, proc_syntax_from_head,
    resolve_comptime_proc, resolve_named_comptime_value, substitute_this_type, syntax,
    syntax_expr_span, type_syntax_from_comptime_expr_in_frame, type_syntax_from_comptime_value,
};

pub(super) struct GeneratedStructLiteral {
    /// The `display` component.
    pub display: String,
    /// The `fields` component.
    pub fields: Vec<FieldDecl>,
    /// The `items` component.
    pub items: Vec<syntax::ItemSyntax>,
    /// The `span` component.
    pub span: Span,
    /// The `canonical_path` component.
    pub canonical_path: CanonicalPath,
    /// The `provenance` component.
    pub provenance: Provenance,
}

struct GeneratedMembersCtx<'a> {
    parent_path: &'a CanonicalPath,
    parent_container_id: ContainerId,
    this_ty: &'a Type,
    provenance: &'a Provenance,
}

impl<'a, 'b> ComptimeVm<'a, 'b> {
    pub(super) fn new(
        module_envs: &'a ComptimeModuleEnvs<'a>,
        seen_instantiations: &'b mut ComptimeInstantiations,
        next_decl_id: &'b mut u32,
        next_container_id: &'b mut u32,
        diagnostics: &'b mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            assertion_captures: None,
            assertion_stack: Vec::new(),
            module_envs,
            seen_instantiations,
            next_decl_id,
            next_container_id,
            diagnostics,
        }
    }

    pub(super) fn execute_call(&mut self, call: &ComptimeCall<'a>) -> Option<ComptimeVmResult> {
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
                .map(|(param, arg)| {
                    (
                        param.binding.name.clone(),
                        Self::contextualize_comptime_value(arg.clone(), &param.binding.ty),
                    )
                })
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
        let captures = self.assertion_captures.take();
        self.assertion_stack.push((
            call.proc_head.canonical_path.mangle(),
            call.caller_module_key.clone(),
            call.call_span,
        ));
        let result = self.execute_block(&body, &mut frame, &mut effects);
        self.assertion_stack.pop();
        self.assertion_captures = captures;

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
                        } => {
                            let provenance = self.call_provenance(frame)?;
                            self.instantiate_struct_literal(
                                GeneratedStructLiteral {
                                    display: Self::local_struct_display(frame, name),
                                    fields,
                                    items,
                                    span,
                                    canonical_path: frame
                                        .proc_head
                                        .canonical_path
                                        .child(name)
                                        .with_instantiation(
                                            InstantiationKey::from_arg_displays(
                                                &frame.arg_displays,
                                            )
                                            .as_str(),
                                        ),
                                    provenance,
                                },
                                frame,
                                effects,
                            )?
                        }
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
                        let mut pattern_bindings = HashMap::new();
                        if Self::match_pattern(&matched, &arm.pattern, &mut pattern_bindings) {
                            let mut arm_frame = frame.clone();
                            arm_frame.locals.extend(pattern_bindings);
                            if let Some((guard, guard_span)) = &arm.guard {
                                match self.eval_expr(guard, &arm_frame, effects)? {
                                    ComptimeValue::Bool(true) => {}
                                    ComptimeValue::Bool(false) => continue,
                                    actual => {
                                        self.diagnostics.push(
                                            Diagnostic::match_guard_type_mismatch(
                                                display_comptime_value(&actual),
                                                Some(*guard_span),
                                            ),
                                        );
                                        return None;
                                    }
                                }
                            }
                            matched_arm = true;
                            let diagnostic_count = self.diagnostics.len();
                            if let Some(result) =
                                self.execute_block(&arm.block, &mut arm_frame, effects)
                            {
                                return Some(result);
                            }
                            if self.diagnostics.len() != diagnostic_count {
                                return None;
                            }
                            break;
                        }
                    }
                    if !matched_arm {
                        self.diagnostics
                            .push(Diagnostic::comptime_match_no_arm(Some(*span)));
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

    pub(super) fn collect_link_directives(
        &mut self,
        expr: &syntax::ExprSyntax,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Vec<LinkDirective>> {
        let syntax::ExprSyntax::Call(callee, args, _) = expr else {
            return None;
        };
        let syntax::ExprSyntax::Builtin(name) = callee.as_ref() else {
            return None;
        };
        if name.name == "linkSystemLibrary" {
            self.diagnostics
                .push(Diagnostic::legacy_link_system_library_builtin(Some(
                    name.span,
                )));
            return None;
        }
        if name.name != "link" {
            return None;
        }
        if args.len() != 1 {
            self.diagnostics
                .push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@link",
                    "a single comptime `Link` or `LinkSet` value",
                    Some(syntax_expr_span(expr)),
                ));
            return None;
        }

        let Some(link_expr) = lower_comptime_expr(&args[0]) else {
            self.diagnostics
                .push(Diagnostic::link_expects_comptime_expression(Some(
                    syntax_expr_span(&args[0]),
                )));
            return None;
        };

        match self.eval_expr(&link_expr, frame, effects)? {
            ComptimeValue::Link(link) => Some(vec![link]),
            ComptimeValue::LinkSet(links) => Some(links),
            _ => {
                self.diagnostics
                    .push(Diagnostic::link_result_type_mismatch(Some(
                        syntax_expr_span(&args[0]),
                    )));
                None
            }
        }
    }

    pub(super) fn eval_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let value = self.eval_uncaptured_expr(expr, frame, effects)?;
        if let Some(captures) = &mut self.assertion_captures
            && let Some(label) = super::assertion::capture_label(expr)
        {
            if captures.len() == ysa_diagnostics::assertion::ASSERT_CAPTURE_LIMIT {
                self.diagnostics.push(Diagnostic::invalid_builtin_use(
                    "@assert",
                    "exceeds 64 captured expressions; split the condition",
                    Some(frame.call_span),
                ));
                return None;
            }
            captures.push((label, value.clone()));
        }
        Some(value)
    }

    fn eval_uncaptured_expr(
        &mut self,
        expr: &ComptimeExprIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match expr {
            ComptimeExprIr::Assert {
                condition,
                text,
                message,
                span,
            } => self.eval_assertion(condition, text, message.as_deref(), *span, frame, effects),
            ComptimeExprIr::Int(value) => Some(ComptimeValue::Int(*value)),
            ComptimeExprIr::Bool(value) => Some(ComptimeValue::Bool(*value)),
            ComptimeExprIr::String(value) => Some(ComptimeValue::String(value.clone())),
            ComptimeExprIr::Array(values, _) => values
                .iter()
                .map(|value| self.eval_expr(value, frame, effects))
                .collect::<Option<Vec<_>>>()
                .map(ComptimeValue::Array),
            ComptimeExprIr::StructValue(fields, _) => fields
                .iter()
                .map(|(name, value)| Some((name.clone(), self.eval_expr(value, frame, effects)?)))
                .collect::<Option<Vec<_>>>()
                .map(ComptimeValue::StructValue),
            ComptimeExprIr::OptionNone(_) => Some(ComptimeValue::OptionNone),
            ComptimeExprIr::OptionSome(value, _) => Some(ComptimeValue::OptionSome(Box::new(
                self.eval_expr(value, frame, effects)?,
            ))),
            ComptimeExprIr::Variant {
                type_name,
                name,
                payload,
                ..
            } => Some(ComptimeValue::Variant {
                type_name: type_name.clone(),
                name: name.clone(),
                payload: match payload {
                    Some(payload) => Some(Box::new(self.eval_expr(payload, frame, effects)?)),
                    None => None,
                },
            }),
            ComptimeExprIr::Type(ty) => self
                .lower_type_in_frame(ty, frame, effects)
                .map(ComptimeValue::Type),
            ComptimeExprIr::Name(name) => self.resolve_name_in_frame(name, frame),
            ComptimeExprIr::Field(base, field, span) => {
                self.eval_field(base, field, *span, frame, effects)
            }
            ComptimeExprIr::StructType { members, span } => {
                self.eval_struct_type(members, *span, frame, effects)
            }
            ComptimeExprIr::BuiltinCall {
                builtin,
                args,
                span,
            } => self.eval_builtin_call(builtin, args, *span, frame, effects),
            ComptimeExprIr::Call { callee, args, span } => {
                self.eval_comptime_proc_call(callee, args, *span, frame, effects)
            }
            ComptimeExprIr::Compare(lhs, op, rhs, span) => {
                let lhs = self.eval_expr(lhs, frame, effects)?;
                let rhs = self.eval_expr(rhs, frame, effects)?;
                if *op == syntax::BinaryOpSyntax::Eq {
                    return self.compare_eq(&lhs, &rhs, *span);
                }
                let (ComptimeValue::Int(lhs), ComptimeValue::Int(rhs)) = (lhs, rhs) else {
                    self.diagnostics.push(Diagnostic::invalid_builtin_use(
                        "comptime comparison",
                        "requires two integers for an ordered comparison",
                        Some(*span),
                    ));
                    return None;
                };
                Some(ComptimeValue::Bool(match op {
                    syntax::BinaryOpSyntax::Lt => lhs < rhs,
                    syntax::BinaryOpSyntax::Le => lhs <= rhs,
                    syntax::BinaryOpSyntax::Gt => lhs > rhs,
                    syntax::BinaryOpSyntax::Ge => lhs >= rhs,
                    _ => return None,
                }))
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

    fn eval_field(
        &mut self,
        base: &ComptimeExprIr,
        field: &str,
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        match self.eval_expr(base, frame, effects)? {
            ComptimeValue::Type(Type::Module(path)) => {
                self.resolve_module_member_value(&path, field, span)
            }
            ComptimeValue::Type(Type::Aggregate(aggregate)) => Some(ComptimeValue::Variant {
                type_name: Some(aggregate.name.to_string()),
                name: field.to_string(),
                payload: None,
            }),
            ComptimeValue::StructValue(fields) => {
                let value = fields
                    .into_iter()
                    .find_map(|(name, value)| (name == field).then_some(value));
                if value.is_none() {
                    self.diagnostics.push(Diagnostic::unknown_struct_field(
                        "comptime value",
                        field,
                        Some(span),
                    ));
                }
                value
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::comptime_field_access_unsupported(Some(span)));
                None
            }
        }
    }

    fn eval_struct_type(
        &mut self,
        members: &[ComptimeStructMemberIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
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
            span,
        })
    }

    fn eval_comptime_proc_call(
        &mut self,
        callee: &[String],
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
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
        let arg_displays = call_args.iter().map(display_comptime_value).collect();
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
            call_span: span,
        };
        let mut result = self.execute_call(&call)?;
        effects.append(&mut result.effects);
        let ComptimeValue::StructLiteral {
            fields,
            items,
            span,
        } = result.value
        else {
            return Some(result.value);
        };
        self.instantiate_struct_literal(
            GeneratedStructLiteral {
                display: comptime_instantiation_display(call.proc_head, &call.arg_displays),
                fields,
                items,
                span,
                canonical_path: CanonicalPath {
                    module: call.caller_module_key.clone(),
                    segments: call.proc_head.canonical_path.segments.clone(),
                    instantiation: Some(
                        InstantiationKey::from_arg_displays(&call.arg_displays)
                            .as_str()
                            .into(),
                    ),
                },
                provenance: Self::call_provenance_from_call(&call),
            },
            frame,
            effects,
        )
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
            "compileError" => {
                if args.len() != 1 {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@compileError",
                            "one string argument",
                            Some(span),
                        ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let message =
                    self.expect_string_value(resolved, span, "@compileError", "a string argument")?;
                self.diagnostics
                    .push(Diagnostic::compile_error(message, Some(span)));
                None
            }
            "systemLibrary" => {
                if args.len() != 1 {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@systemLibrary",
                            "one string argument",
                            Some(span),
                        ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let name = self.expect_string_value(
                    resolved,
                    span,
                    "@systemLibrary",
                    "a string argument",
                )?;
                Some(ComptimeValue::Link(LinkDirective {
                    span,
                    kind: LinkDirectiveKind::SystemLibrary,
                    name,
                    module_key: frame.scope_module.clone(),
                }))
            }
            "jsModule" => {
                if args.len() != 1 {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@jsModule",
                            "one string argument",
                            Some(span),
                        ));
                    return None;
                }
                let resolved = self.eval_expr(&args[0], frame, effects)?;
                let name =
                    self.expect_string_value(resolved, span, "@jsModule", "a string argument")?;
                Some(ComptimeValue::Link(LinkDirective {
                    span,
                    kind: LinkDirectiveKind::JsModule,
                    name,
                    module_key: frame.scope_module.clone(),
                }))
            }
            "objectFile" | "libraryFile" => {
                self.eval_file_link_builtin(builtin, args, span, frame, effects)
            }
            "linkSet" => {
                let mut links = Vec::new();
                for arg in args {
                    match self.eval_expr(arg, frame, effects)? {
                        ComptimeValue::Link(link) => links.push(link),
                        ComptimeValue::LinkSet(nested) => links.extend(nested),
                        _ => {
                            self.diagnostics.push(
                                Diagnostic::builtin_argument_expectation_mismatch(
                                    "@linkSet",
                                    "`Link` or `LinkSet` arguments",
                                    Some(span),
                                ),
                            );
                            return None;
                        }
                    }
                }
                Some(ComptimeValue::LinkSet(links))
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::unknown_comptime_builtin(builtin, Some(span)));
                None
            }
        }
    }

    fn eval_file_link_builtin(
        &mut self,
        builtin: &str,
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let (builtin_name, kind) = if builtin == "objectFile" {
            ("@objectFile", LinkDirectiveKind::ObjectFile)
        } else {
            ("@libraryFile", LinkDirectiveKind::LibraryFile)
        };
        if args.len() != 1 {
            self.diagnostics
                .push(Diagnostic::builtin_argument_count_mismatch(
                    builtin_name,
                    "one string argument",
                    Some(span),
                ));
            return None;
        }
        let resolved = self.eval_expr(&args[0], frame, effects)?;
        let path = self.expect_string_value(resolved, span, builtin_name, "a string argument")?;
        Some(ComptimeValue::Link(LinkDirective {
            span,
            kind,
            name: path,
            module_key: frame.scope_module.clone(),
        }))
    }

    fn resolve_name_in_frame(
        &mut self,
        name: &str,
        frame: &ComptimeFrame,
    ) -> Option<ComptimeValue> {
        if let Some(value) = frame.locals.get(name) {
            return Some(value.clone());
        }

        let declared = self
            .module_envs
            .get(&frame.scope_module)
            .map(|env| env.declared);
        let Some(declared) = declared else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not find the comptime environment for `{}`",
                    frame.scope_module.display()
                ),
                Some(frame.call_span),
            ));
            return None;
        };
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
            self.diagnostics.push(Diagnostic::unknown_module(
                path.module.display(),
                Some(span),
            ));
            return None;
        };
        let Some(member) = env.decl_table.resolve_member(ContainerId(0), field) else {
            self.diagnostics.push(Diagnostic::module_member_missing(
                path.module.display(),
                field,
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
        builtin: &str,
        expectation: &str,
    ) -> Option<String> {
        match value {
            ComptimeValue::String(value) | ComptimeValue::Enum(value) => Some(value),
            _ => {
                self.diagnostics
                    .push(Diagnostic::builtin_argument_expectation_mismatch(
                        builtin,
                        expectation,
                        Some(span),
                    ));
                None
            }
        }
    }

    fn compare_eq(
        &mut self,
        lhs: &ComptimeValue,
        rhs: &ComptimeValue,
        span: Span,
    ) -> Option<ComptimeValue> {
        let result = match (lhs, rhs) {
            (ComptimeValue::Int(lhs), ComptimeValue::Int(rhs)) => Some(lhs == rhs),
            (ComptimeValue::Bool(lhs), ComptimeValue::Bool(rhs)) => Some(lhs == rhs),
            (ComptimeValue::String(lhs), ComptimeValue::String(rhs))
            | (ComptimeValue::Enum(lhs), ComptimeValue::Enum(rhs)) => Some(lhs == rhs),
            _ => match (comptime_tag_name(lhs), comptime_tag_name(rhs)) {
                (Some(lhs), Some(rhs)) => Some(lhs == rhs),
                _ => None,
            },
        };

        if let Some(value) = result {
            Some(ComptimeValue::Bool(value))
        } else {
            self.diagnostics
                .push(Diagnostic::comptime_equality_type_mismatch(Some(span)));
            None
        }
    }

    fn match_pattern(
        value: &ComptimeValue,
        pattern: &MatchPattern,
        bindings: &mut HashMap<String, ComptimeValue>,
    ) -> bool {
        match pattern {
            MatchPattern::Wildcard(_) => true,
            MatchPattern::Binding(binding) => {
                bindings.insert(binding.name.clone(), value.clone());
                true
            }
            MatchPattern::Int(expected, _) => {
                matches!(value, ComptimeValue::Int(actual) if actual == expected)
            }
            MatchPattern::IntRange {
                start,
                end,
                inclusive,
                ..
            } => matches!(value, ComptimeValue::Int(actual)
                if actual >= start && (actual < end || (*inclusive && actual == end))),
            MatchPattern::Bool(expected, _) => {
                matches!(value, ComptimeValue::Bool(actual) if actual == expected)
            }
            MatchPattern::String(expected, _) => {
                matches!(value, ComptimeValue::String(actual) if actual == expected)
            }
            MatchPattern::TagVariant {
                name,
                payload,
                span: _,
            } => {
                let error_payload = match (name.as_str(), value) {
                    ("ok", ComptimeValue::ErrorOk(value))
                    | ("err", ComptimeValue::ErrorErr(value)) => Some(value.as_ref()),
                    _ => None,
                };
                if let Some(value) = error_payload {
                    return payload
                        .as_ref()
                        .is_some_and(|pattern| Self::match_pattern(value, pattern, bindings));
                }
                if let ComptimeValue::Variant {
                    name: actual,
                    payload: actual_payload,
                    ..
                } = value
                {
                    if actual != name {
                        return false;
                    }
                    return match (payload, actual_payload) {
                        (None, None) => true,
                        (Some(pattern), Some(value)) => {
                            Self::match_pattern(value, pattern, bindings)
                        }
                        _ => false,
                    };
                }
                comptime_tag_name(value).is_some_and(|actual| actual == name)
            }
            MatchPattern::OptionNone(_) => {
                matches!(value, ComptimeValue::OptionNone)
            }
            MatchPattern::OptionSome { payload, .. } => {
                let ComptimeValue::OptionSome(value) = value else {
                    return false;
                };
                Self::match_pattern(value, payload, bindings)
            }
            MatchPattern::Struct { fields, .. } => {
                let ComptimeValue::StructValue(values) = value else {
                    return false;
                };
                fields.iter().all(|field| {
                    values
                        .iter()
                        .find_map(|(name, value)| (name == &field.name).then_some(value))
                        .is_some_and(|value| Self::match_pattern(value, &field.pattern, bindings))
                })
            }
        }
    }

    fn contextualize_comptime_value(value: ComptimeValue, expected: &Type) -> ComptimeValue {
        let Type::ErrorUnion { error, .. } = expected else {
            return value;
        };
        if matches!(
            value,
            ComptimeValue::ErrorOk(_) | ComptimeValue::ErrorErr(_)
        ) {
            return value;
        }
        let is_error = match (error.as_ref(), &value) {
            (
                Type::Aggregate(aggregate),
                ComptimeValue::Variant {
                    type_name: Some(type_name),
                    ..
                },
            ) => type_name
                .rsplit('.')
                .next()
                .is_some_and(|name| name == aggregate.name.as_ref()),
            _ => false,
        };
        if is_error {
            ComptimeValue::ErrorErr(Box::new(value))
        } else {
            ComptimeValue::ErrorOk(Box::new(value))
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
                    _ => None,
                }
            }
            ComptimeTypeIr::Call { callee, args, span } => {
                self.lower_comptime_type_call(callee, args, *span, frame, effects)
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
                let allocator = self.lower_allocator_in_frame(allocator.as_deref(), frame, effects);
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
                let allocator = self.lower_allocator_in_frame(allocator.as_deref(), frame, effects);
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
                let allocator = self.lower_allocator_in_frame(allocator.as_deref(), frame, effects);
                Some(Type::Pointer {
                    pointee: Arc::new(self.lower_type_in_frame(pointee, frame, effects)?),
                    mutable: *mutable,
                    gc_managed: matches!(allocator, Some(AllocatorKind::Gc)),
                    allocator,
                })
            }
            ComptimeTypeIr::Proc {
                params,
                return_type,
            } => self.lower_proc_type_in_frame(params, return_type, frame, effects),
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

    fn lower_proc_type_in_frame(
        &mut self,
        params: &[(String, ComptimeTypeIr)],
        return_type: &ComptimeTypeIr,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        Some(Type::Proc {
            params: params
                .iter()
                .map(|(name, ty)| {
                    Some(ProcTypeParam {
                        name: name.clone(),
                        ty: self.lower_type_in_frame(ty, frame, effects)?,
                    })
                })
                .collect::<Option<Vec<_>>>()?
                .into(),
            return_type: Arc::new(self.lower_type_in_frame(return_type, frame, effects)?),
        })
    }

    fn lower_allocator_in_frame(
        &mut self,
        allocator: Option<&ComptimeExprIr>,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<AllocatorKind> {
        match allocator.and_then(|expr| self.eval_expr(expr, frame, effects)) {
            Some(ComptimeValue::Allocator(allocator)) => Some(allocator),
            _ => None,
        }
    }

    fn lower_comptime_type_call(
        &mut self,
        callee: &[String],
        args: &[ComptimeExprIr],
        span: Span,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<Type> {
        let Some(target) = resolve_comptime_proc(
            self.module_envs,
            &frame.scope_module,
            frame.scope_container_id,
            callee,
        ) else {
            self.diagnostics.push(Diagnostic::unknown_comptime_proc(
                display_string_segments(callee, "."),
                Some(span),
            ));
            return None;
        };
        let resolved_args = args
            .iter()
            .map(|arg| self.eval_expr(arg, frame, effects))
            .collect::<Option<Vec<_>>>()?;
        let arg_displays = args
            .iter()
            .zip(&resolved_args)
            .map(|(arg, value)| comptime_arg_display_in_frame(arg, value, frame))
            .collect();
        let arg_type_syntaxes = args
            .iter()
            .zip(&resolved_args)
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
            call_span: span,
        };
        let mut result = self.execute_call(&call)?;
        effects.append(&mut result.effects);
        match result.value {
            ComptimeValue::Type(ty) => Some(ty),
            ComptimeValue::StructLiteral { .. } => {
                Some(Type::Aggregate(AggregateType::unresolved(
                    comptime_instantiation_display(call.proc_head, &call.arg_displays),
                )))
            }
            _ => None,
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

    pub(super) fn instantiate_struct_literal(
        &mut self,
        literal: GeneratedStructLiteral,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> Option<ComptimeValue> {
        let GeneratedStructLiteral {
            display,
            fields,
            items,
            span,
            canonical_path,
            provenance,
        } = literal;
        let Some(declared) = self
            .module_envs
            .get(&canonical_path.module)
            .map(|env| env.declared)
        else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not find the comptime environment for `{}`",
                    canonical_path.module.display()
                ),
                Some(span),
            ));
            return None;
        };
        let generated_identity = generated_type_identity(&canonical_path, &provenance);
        let instantiation_key = InstantiationKey::new(display.clone());
        if !self
            .seen_instantiations
            .contains(&canonical_path.module, &instantiation_key)
        {
            let decl_id = DeclId(*self.next_decl_id);
            *self.next_decl_id += 1;
            let container_id = ContainerId(*self.next_container_id);
            *self.next_container_id += 1;
            let mut decl_interner = SymbolInterner::new();
            self.seen_instantiations.insert(
                canonical_path.module.clone(),
                instantiation_key.clone(),
                ComptimeInstantiation {
                    decl_id,
                    container_id,
                },
            );
            effects.push(VmEffect::Register(RegistrationRequest::Struct {
                head: StructDecl {
                    decl_id,
                    container_id,
                    parent_container_id: declared.root_container,
                    canonical_path: canonical_path.clone(),
                    generated_identity: Some(generated_identity.clone()),
                    source_name: decl_interner.name(&display, span),
                    name: display.clone().into(),
                    visibility: Visibility::Private,
                    kind: AggregateKind::Struct,
                    note: None,
                    fields: fields.into(),
                },
                container: Container {
                    container_id,
                    kind: ContainerKind::Struct,
                    name: Some(display.clone()),
                    decl_id: Some(decl_id),
                    parent_container_id: Some(declared.root_container),
                    canonical_path: canonical_path.clone(),
                    members: crate::ContainerMembers::new(),
                },
                provenance: provenance.clone(),
            }));
            let this_ty = Type::Aggregate(AggregateType {
                decl_id,
                module_key: Some(canonical_path.module.clone()),
                generated_identity: Some(generated_identity.clone()),
                name: display.clone().into(),
            });
            let members_ctx = GeneratedMembersCtx {
                parent_path: &canonical_path,
                parent_container_id: container_id,
                this_ty: &this_ty,
                provenance: &provenance,
            };
            self.register_generated_members(&items, frame, &members_ctx, effects);
        }
        let Some(decl_id) = self
            .seen_instantiations
            .get(&canonical_path.module, &instantiation_key)
            .map(|instantiation| instantiation.decl_id)
        else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!("generated struct `{display}` was not recorded"),
                Some(span),
            ));
            return None;
        };
        Some(ComptimeValue::Type(Type::Aggregate(AggregateType {
            decl_id,
            module_key: Some(canonical_path.module),
            generated_identity: Some(generated_identity),
            name: display.into(),
        })))
    }

    fn invalid_generated_signature(&mut self, span: Span, frame: &ComptimeFrame) {
        self.diagnostics.push(
            Diagnostic::compile_error(
                "could not resolve generated procedure signature",
                Some(span),
            )
            .with_source_path(frame.scope_module.display()),
        );
    }

    #[expect(
        clippy::too_many_lines,
        reason = "generated member dispatch keeps each declaration registration transaction explicit"
    )]
    fn register_generated_members(
        &mut self,
        items: &[syntax::ItemSyntax],
        frame: &ComptimeFrame,
        ctx: &GeneratedMembersCtx<'_>,
        effects: &mut Vec<VmEffect>,
    ) {
        for item in items {
            let (item, public) = item.declaration();
            let visibility = if public {
                Visibility::Public
            } else {
                Visibility::Private
            };
            match item {
                syntax::ItemSyntax::Public { item, .. } => self.register_generated_members(
                    std::slice::from_ref(item.as_ref()),
                    frame,
                    ctx,
                    effects,
                ),
                syntax::ItemSyntax::Directive(_)
                | syntax::ItemSyntax::Test(_)
                | syntax::ItemSyntax::Union(_) => {}
                syntax::ItemSyntax::Proc(proc_syntax) => {
                    // Resolve the original signature in the generic frame so type parameters
                    // retain their defining module before syntax substitution.
                    let proc = instantiate_proc_syntax(proc_syntax, frame);
                    let decl_id = DeclId(*self.next_decl_id);
                    *self.next_decl_id += 1;
                    let mut param_interner = SymbolInterner::new();
                    let params = proc_syntax
                        .params
                        .iter()
                        .map(|param| {
                            let ty = lower_comptime_type(&param.ty)?;
                            let mut ty = self.lower_type_in_frame(&ty, frame, effects)?;
                            substitute_this_type(&mut ty, ctx.this_ty);
                            Some(ProcParam {
                                name: param_interner.name(&param.name, param.name_span),
                                mode: comptime_proc_param_mode(proc.comptime, &ty),
                                binding: Binding {
                                    name: param.name.clone(),
                                    definition_span: param.name_span,
                                    note: None,
                                    ty,
                                    reassignable: param.mutable,
                                    mutable: param.mutable,
                                },
                                constraints: ProtocolConstraints::new(),
                            })
                        })
                        .collect::<Option<Vec<_>>>();
                    let Some(params) = params else {
                        self.invalid_generated_signature(proc.name_span, frame);
                        return;
                    };
                    let mut return_type = if let Some(ty) = &proc_syntax.return_type {
                        let Some(ty) = lower_comptime_type(ty)
                            .and_then(|ty| self.lower_type_in_frame(&ty, frame, effects))
                        else {
                            self.invalid_generated_signature(proc.name_span, frame);
                            return;
                        };
                        ty
                    } else {
                        Type::Unit
                    };
                    substitute_this_type(&mut return_type, ctx.this_ty);
                    let head = ProcHead {
                        decl_id,
                        origin_decl_id: None,
                        container_id: ctx.parent_container_id,
                        canonical_path: ctx.parent_path.child(&proc.name),
                        source_name: param_interner.name(&proc.name, proc.name_span),
                        name: proc.name.clone().into(),
                        visibility,
                        note: proc.note.clone(),
                        comptime: proc.comptime,
                        params: params.into(),
                        return_type,
                    };
                    let proc_syntax = proc_syntax_from_head(&proc, &head);
                    effects.push(VmEffect::Register(RegistrationRequest::Proc {
                        head: head.clone(),
                        syntax: Some(proc_syntax),
                        provenance: ctx.provenance.clone(),
                    }));
                    effects.push(VmEffect::Register(RegistrationRequest::ContainerMember {
                        container_id: ctx.parent_container_id,
                        member_decl_id: head.decl_id,
                        provenance: ctx.provenance.clone(),
                    }));
                }
                syntax::ItemSyntax::Const(item) => {
                    let item = instantiate_const_syntax(item, frame);
                    let decl_id = DeclId(*self.next_decl_id);
                    *self.next_decl_id += 1;
                    let head = ConstHead {
                        decl_id,
                        container_id: ctx.parent_container_id,
                        canonical_path: ctx.parent_path.child(&item.name),
                        source_name: SymbolInterner::new().name(&item.name, item.name_span),
                        name: item.name.clone().into(),
                        visibility,
                        note: item.note.clone(),
                    };
                    effects.push(VmEffect::Register(RegistrationRequest::Const {
                        head: head.clone(),
                        syntax: Some(item),
                        provenance: ctx.provenance.clone(),
                    }));
                    effects.push(VmEffect::Register(RegistrationRequest::ContainerMember {
                        container_id: ctx.parent_container_id,
                        member_decl_id: head.decl_id,
                        provenance: ctx.provenance.clone(),
                    }));
                }
                syntax::ItemSyntax::Struct(_)
                | syntax::ItemSyntax::Protocol(_)
                | syntax::ItemSyntax::Tag(_)
                | syntax::ItemSyntax::Flags(_)
                | syntax::ItemSyntax::Error(_)
                | syntax::ItemSyntax::Opaque(_) => {
                    self.diagnostics
                        .push(Diagnostic::anonymous_struct_nested_item_unsupported(Some(
                            ctx.provenance.origin_span,
                        )));
                }
            }
        }
    }

    fn local_struct_display(frame: &ComptimeFrame, binding_name: &str) -> String {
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

    fn call_provenance(&mut self, frame: &ComptimeFrame) -> Option<Provenance> {
        let declared = self
            .module_envs
            .get(&frame.scope_module)
            .map(|env| env.declared);
        let Some(declared) = declared else {
            self.diagnostics.push(Diagnostic::compile_error(
                format!(
                    "compiler could not find the comptime environment for `{}`",
                    frame.scope_module.display()
                ),
                Some(frame.call_span),
            ));
            return None;
        };
        Some(Provenance {
            origin_module_key: declared.module_key.clone(),
            origin_module_id: declared.module_id,
            origin_span: frame.call_span,
            origin_decl_id: Some(frame.proc_head.decl_id),
            origin_container_id: Some(frame.proc_head.container_id),
            instantiation_key: Some(InstantiationKey::from_arg_displays(&frame.arg_displays)),
        })
    }

    fn call_provenance_from_call(call: &ComptimeCall<'a>) -> Provenance {
        Provenance {
            origin_module_key: call.declared.module_key.clone(),
            origin_module_id: call.declared.module_id,
            origin_span: call.call_span,
            origin_decl_id: Some(call.proc_head.decl_id),
            origin_container_id: Some(call.proc_head.container_id),
            instantiation_key: Some(InstantiationKey::from_arg_displays(&call.arg_displays)),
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
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@slice",
                            "2 arguments",
                            Some(span),
                        ));
                    return None;
                }
                let ComptimeValue::Allocator(allocator) =
                    self.eval_expr(&args[0], frame, effects)?
                else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@slice",
                            "an `Allocator` as its first argument",
                            Some(span),
                        ));
                    return None;
                };
                let ComptimeValue::Type(element) = self.eval_expr(&args[1], frame, effects)? else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@slice",
                            "a type as its second argument",
                            Some(span),
                        ));
                    return None;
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
                        .push(Diagnostic::builtin_argument_count_mismatch(
                            "@ptr",
                            "2 arguments",
                            Some(span),
                        ));
                    return None;
                }
                let ComptimeValue::Allocator(allocator) =
                    self.eval_expr(&args[0], frame, effects)?
                else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@ptr",
                            "an `Allocator` as its first argument",
                            Some(span),
                        ));
                    return None;
                };
                let ComptimeValue::Type(pointee) = self.eval_expr(&args[1], frame, effects)? else {
                    self.diagnostics
                        .push(Diagnostic::builtin_argument_expectation_mismatch(
                            "@ptr",
                            "a type as its second argument",
                            Some(span),
                        ));
                    return None;
                };
                Some(Type::Pointer {
                    pointee: Arc::new(pointee),
                    mutable: true,
                    gc_managed: matches!(allocator, AllocatorKind::Gc),
                    allocator: Some(allocator),
                })
            }
            _ => {
                self.diagnostics
                    .push(Diagnostic::unknown_builtin_type_constructor(
                        builtin,
                        Some(span),
                    ));
                None
            }
        }
    }
}

fn generated_type_identity(
    canonical_path: &CanonicalPath,
    provenance: &Provenance,
) -> CanonicalPath {
    CanonicalPath {
        module: provenance.origin_module_key.clone(),
        segments: canonical_path.segments.clone(),
        instantiation: canonical_path.instantiation.clone(),
    }
}
