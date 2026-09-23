use crate::comptime::{
    AggregateKind, AggregateType, Binding, CanonicalPath, ComptimeCall, ComptimeFrame,
    ComptimeInstantiation, ComptimeValue, ComptimeVm, ConstHead, Container, ContainerId,
    ContainerKind, DeclId, Diagnostic, FieldDecl, InstantiationKey, ProcHead, ProcParam,
    ProtocolConstraints, Provenance, RegistrationRequest, Span, StructDecl, SymbolInterner, Type,
    Visibility, VmEffect, comptime_proc_param_mode, instantiate_const_syntax,
    instantiate_proc_syntax, lower_comptime_type, proc_syntax_from_head, substitute_this_type,
    syntax,
};

pub(in crate::comptime) struct GeneratedStructLiteral {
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

impl<'a> ComptimeVm<'a, '_> {
    pub(in crate::comptime) fn instantiate_struct_literal(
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

    pub(super) fn local_struct_display(frame: &ComptimeFrame, binding_name: &str) -> String {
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

    pub(super) fn call_provenance(&mut self, frame: &ComptimeFrame) -> Option<Provenance> {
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

    pub(super) fn call_provenance_from_call(call: &ComptimeCall<'a>) -> Provenance {
        Provenance {
            origin_module_key: call.declared.module_key.clone(),
            origin_module_id: call.declared.module_id,
            origin_span: call.call_span,
            origin_decl_id: Some(call.proc_head.decl_id),
            origin_container_id: Some(call.proc_head.container_id),
            instantiation_key: Some(InstantiationKey::from_arg_displays(&call.arg_displays)),
        }
    }
}
