//! Database-facing definition, completion, and hover queries.
use ysa_diagnostics::{DiagnosticKind, Span, TypeMismatchGuidance};
use ysa_sema::sema_visit::{SemaVisitor, walk_stmt};
use ysa_sema::{
    AggregateKind, Decl, DeclHead, ModuleKey, ModuleRegistry, SemanticModule, StructInfo, Type,
    Visibility, source_module_decl_table,
};

use super::{
    CodeAction, CompletionItem, Database, DefinitionLocation, HoverInfo, InlayHint, SemanticToken,
    SemanticTokenKind, SignatureHelp, SourceId, SourceProgram, builtin_completions,
    builtin_prefix_at, collect_local_completions_from_block, completion_struct_table, display_type,
    display_value, elaborated_module_query, expected_type_for_inferred_member,
    final_typed_module_query, full_typed_module_query, identifier_prefix_at,
    imported_module_registry_query, inferred_member_prefix_at, is_member_name_at,
    member_completion_context, proc_expr_facts_query, resolved_expr_at, tag_variant_completions,
    type_references_query, typed_module_query,
};

impl Database {
    /// Returns conservative source edits derived from structured diagnostics.
    #[must_use]
    pub fn code_actions(&self, source_id: SourceId, range: Span) -> Vec<CodeAction> {
        let source_text = self.lookup_source(source_id).text(self);
        self.full_diagnostics(source_id)
            .into_iter()
            .filter_map(|diagnostic| {
                let span = diagnostic.span?;
                if span.end < range.start || range.end < span.start {
                    return None;
                }
                let guidance = match diagnostic.kind {
                    DiagnosticKind::ReturnTypeMismatch { guidance, .. }
                    | DiagnosticKind::BindingTypeMismatch { guidance, .. }
                    | DiagnosticKind::AssignmentTypeMismatch { guidance, .. }
                    | DiagnosticKind::OrElseFallbackTypeMismatch { guidance, .. }
                    | DiagnosticKind::GiveTypeMismatch { guidance, .. } => guidance,
                    _ => None,
                }?;
                match guidance {
                    TypeMismatchGuidance::HandleErrorUnion => Some(CodeAction {
                        title: "Propagate the error union with `try`".to_string(),
                        span: Span::new(span.start, span.start),
                        new_text: "try ".to_string(),
                    }),
                    TypeMismatchGuidance::MatchNullable
                    | TypeMismatchGuidance::IntegerOutOfRange { .. } => None,
                    // Only a plain decimal literal becomes a float by adding `.0`.
                    TypeMismatchGuidance::FloatLiteral => {
                        let literal = source_text.get(span.start..span.end)?;
                        (!literal.is_empty()
                            && literal
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || byte == b'_'))
                        .then(|| CodeAction {
                            title: format!("Write the float literal `{literal}.0`"),
                            span: Span::new(span.end, span.end),
                            new_text: ".0".to_string(),
                        })
                    }
                }
            })
            .collect()
    }

    /// Returns inferred binding type hints from analyzed procedure bodies.
    #[must_use]
    pub fn inlay_hints(&self, source_id: SourceId) -> Vec<InlayHint> {
        let source = self.lookup_source(source_id);
        let source_text = source.text(self);
        let typed = full_typed_module_query(self, source);
        let mut collector = InlayHintCollector {
            source: &source_text,
            hints: Vec::new(),
        };
        for decl in &typed.module.decls {
            if let Decl::Proc(proc) = decl {
                SemaVisitor::visit_block(&mut collector, &proc.body);
            }
        }
        collector.hints.sort_by_key(|hint| hint.position);
        collector.hints
    }

    /// Returns declaration and reference tokens classified by resolved semantic type.
    #[must_use]
    pub fn semantic_tokens(&self, source_id: SourceId) -> Vec<SemanticToken> {
        let source = self.lookup_source(source_id);
        let typed = typed_module_query(self, source);
        let mut tokens = Vec::new();
        for (index, decl) in typed.module.decls.iter().enumerate() {
            let (span, kind) = match decl {
                Decl::Struct(item) => (item.source_name.span, SemanticTokenKind::Type),
                Decl::Protocol(item) => (item.source_name.span, SemanticTokenKind::Interface),
                Decl::Const(item) => (item.source_name.span, SemanticTokenKind::Variable),
                Decl::Proc(item) => (item.source_name.span, SemanticTokenKind::Function),
            };
            tokens.push(SemanticToken { span, kind });
            if matches!(decl, Decl::Proc(_)) {
                tokens.extend(
                    proc_expr_facts_query(
                        self,
                        source,
                        crate::query_index(index, "semantic token procedure declaration"),
                    )
                    .iter()
                    .filter(|fact| fact.resolved_to.is_some())
                    .map(|fact| SemanticToken {
                        span: fact.span,
                        kind: semantic_kind_for_fact(fact),
                    }),
                );
            }
        }
        tokens.extend(
            type_references_query(self, source)
                .iter()
                .map(|reference| SemanticToken {
                    span: reference.span,
                    kind: SemanticTokenKind::Type,
                }),
        );
        tokens.extend(typed.module.exports.iter().map(|export| SemanticToken {
            span: export.reference_span,
            kind: SemanticTokenKind::Function,
        }));
        tokens.sort_by_key(|token| (token.span.start, token.span.end));
        tokens.dedup_by_key(|token| (token.span.start, token.span.end));
        tokens
    }

    /// Returns signature help using the resolved type of the innermost call's callee.
    #[must_use]
    pub fn signature_help_at(
        &self,
        source_id: SourceId,
        byte_offset: usize,
    ) -> Option<SignatureHelp> {
        let source = self.lookup_source(source_id);
        let (open_offset, active_parameter) = call_context_at(&source.text(self), byte_offset)?;
        let callee_offset = source.text(self)[..open_offset]
            .char_indices()
            .rev()
            .find(|(_, character)| !character.is_whitespace())?
            .0;
        let typed = typed_module_query(self, source);
        let fact = typed
            .module
            .decls
            .iter()
            .enumerate()
            .filter(|(_, decl)| matches!(decl, Decl::Proc(_)))
            .flat_map(|(index, _)| {
                proc_expr_facts_query(
                    self,
                    source,
                    crate::query_index(index, "signature help procedure declaration"),
                )
                .as_ref()
                .clone()
                .into_iter()
            })
            .filter(|fact| fact.span.start <= callee_offset && callee_offset < fact.span.end)
            .min_by_key(|fact| fact.span.end.saturating_sub(fact.span.start))?;
        let Type::Proc {
            params,
            return_type,
        } = &fact.ty
        else {
            return None;
        };
        let parameters = params
            .iter()
            .map(|param| format!("{}: {}", param.name, display_type(&param.ty)))
            .collect::<Vec<_>>();
        let parameter_display = parameters.join(", ");
        let label = format!("proc({}) {}", parameter_display, display_type(return_type));
        Some(SignatureHelp {
            label,
            active_parameter: active_parameter.min(parameters.len().saturating_sub(1)),
            parameters,
        })
    }

    /// Finds every loaded source occurrence resolved to the declaration at `byte_offset`.
    #[must_use]
    pub fn references_at(
        &self,
        source_id: SourceId,
        byte_offset: usize,
    ) -> Vec<DefinitionLocation> {
        let Some(target) = self.definition_at(source_id, byte_offset) else {
            return Vec::new();
        };
        let mut locations = vec![target.clone()];
        for candidate_id in self.all_source_ids() {
            let candidate = self.lookup_source(candidate_id);
            let module_key = ModuleKey::SourcePath(candidate.path(self).into());
            for reference in type_references_query(self, candidate).iter() {
                if self
                    .definition_at(candidate_id, reference.span.start)
                    .as_ref()
                    == Some(&target)
                {
                    locations.push(self.definition_location(module_key.clone(), reference.span));
                }
            }
            let typed = typed_module_query(self, candidate);
            for export in &typed.module.exports {
                if export.canonical_path.module == target.module_key
                    && typed.module.decls.iter().any(|decl| {
                        matches!(decl, Decl::Proc(proc)
                            if proc.decl_id == export.decl_id
                                && proc.source_name.span == target.span)
                    })
                {
                    locations
                        .push(self.definition_location(module_key.clone(), export.reference_span));
                }
            }
            for (index, decl) in typed.module.decls.iter().enumerate() {
                if !matches!(decl, Decl::Proc(_)) {
                    continue;
                }
                let facts = proc_expr_facts_query(
                    self,
                    candidate,
                    crate::query_index(index, "references procedure declaration"),
                );
                for fact in facts.iter() {
                    let Some(resolved) = fact.resolved_to.as_ref() else {
                        continue;
                    };
                    if resolved.definition_module == target.module_key
                        && resolved.definition_span == target.span
                    {
                        locations.push(self.definition_location(module_key.clone(), fact.span));
                    }
                }
            }
        }
        locations.sort_by(|left, right| {
            left.source_path
                .cmp(&right.source_path)
                .then(left.span.start.cmp(&right.span.start))
                .then(left.span.end.cmp(&right.span.end))
        });
        locations.dedup();
        locations
    }

    /// Performs the database `definition_at` operation.
    pub fn definition_at(
        &self,
        source_id: SourceId,
        byte_offset: usize,
    ) -> Option<DefinitionLocation> {
        let source = self.lookup_source(source_id);
        let current_module = ModuleKey::SourcePath(source.path(self).into());
        let typed = typed_module_query(self, source);
        if let Some(export) = typed.module.exports.iter().find(|export| {
            export.reference_span.start <= byte_offset && byte_offset < export.reference_span.end
        }) && let Some(Decl::Proc(proc)) = typed
            .module
            .decls
            .iter()
            .find(|decl| matches!(decl, Decl::Proc(proc) if proc.decl_id == export.decl_id))
        {
            return Some(
                self.definition_location(proc.canonical_path.module.clone(), proc.source_name.span),
            );
        }
        for decl in &typed.module.decls {
            match decl {
                Decl::Struct(item)
                    if item.source_name.span.start <= byte_offset
                        && byte_offset < item.source_name.span.end =>
                {
                    return Some(self.definition_location(
                        item.canonical_path.module.clone(),
                        item.source_name.span,
                    ));
                }
                Decl::Proc(item)
                    if item.source_name.span.start <= byte_offset
                        && byte_offset < item.source_name.span.end =>
                {
                    return Some(self.definition_location(
                        item.canonical_path.module.clone(),
                        item.source_name.span,
                    ));
                }
                _ => {}
            }
        }
        if let Some(reference) = type_references_query(self, source)
            .iter()
            .find(|reference| {
                reference.span.start <= byte_offset && byte_offset < reference.span.end
            })
        {
            return Some(self.definition_location(
                reference.definition_module.clone(),
                reference.definition_span,
            ));
        }
        for (index, decl) in typed.module.decls.iter().enumerate() {
            if matches!(decl, Decl::Proc(_)) {
                let expr_facts = proc_expr_facts_query(
                    self,
                    source,
                    crate::query_index(index, "IDE procedure declaration"),
                );
                if let Some(fact) = expr_facts.iter().find(|fact| {
                    fact.span.start <= byte_offset
                        && byte_offset < fact.span.end
                        && fact.resolved_to.is_some()
                }) {
                    return fact.resolved_to.as_ref().map(|resolved| {
                        self.definition_location(
                            resolved.definition_module.clone(),
                            resolved.definition_span,
                        )
                    });
                }
            }
        }
        let final_typed = final_typed_module_query(self, source);
        for decl in &final_typed.module.decls {
            let Decl::Proc(proc) = decl else {
                continue;
            };
            if let Some(resolved) = resolved_expr_at(&proc.body, byte_offset) {
                return Some(
                    self.definition_location(current_module.clone(), resolved.definition_span),
                );
            }
        }
        if is_member_name_at(&source.text(self), byte_offset)
            && let Some(reference) = type_references_query(self, source)
                .iter()
                .filter(|reference| reference.span.end <= byte_offset)
                .max_by_key(|reference| reference.span.start)
        {
            return Some(self.definition_location(
                reference.definition_module.clone(),
                reference.definition_span,
            ));
        }
        None
    }

    /// Performs the database `definition_note_at` operation.
    pub fn definition_note_at(&self, source_id: SourceId, byte_offset: usize) -> Option<String> {
        let definition = self.definition_at(source_id, byte_offset)?;
        self.find_definition_note_at_location(&definition)
    }

    /// Performs the database `completions_at` operation.
    pub fn completions_at(&self, source_id: SourceId, byte_offset: usize) -> Vec<CompletionItem> {
        let source = self.lookup_source(source_id);
        let source_file = self.source(source_id);
        if let Some(prefix) = builtin_prefix_at(&source_file.text, byte_offset) {
            return builtin_completions(&prefix);
        }
        if let Some(prefix) = inferred_member_prefix_at(&source_file.text, byte_offset) {
            let typed = full_typed_module_query(self, source);
            let module_registry = imported_module_registry_query(self, source);
            let struct_table = completion_struct_table(&typed.module, &module_registry);
            let Some(expected_ty) = expected_type_for_inferred_member(
                &typed.module,
                &module_registry,
                &struct_table,
                byte_offset,
            ) else {
                return Vec::new();
            };
            return tag_variant_completions(&struct_table, &expected_ty, &prefix);
        }
        let local_prefix = identifier_prefix_at(&source_file.text, byte_offset);
        if let Some(context) = member_completion_context(&source_file.text, byte_offset) {
            let typed = full_typed_module_query(self, source);
            let module_registry = imported_module_registry_query(self, source);
            let mut struct_table = None;
            for (index, decl) in typed.module.decls.iter().enumerate() {
                if matches!(decl, Decl::Proc(_)) {
                    let expr_facts = proc_expr_facts_query(
                        self,
                        source,
                        crate::query_index(index, "IDE procedure declaration"),
                    );
                    let Some(base_fact) = expr_facts.iter().rev().find(|fact| {
                        fact.span.start == context.base_start && fact.span.end == context.base_end
                    }) else {
                        continue;
                    };
                    match &base_fact.ty {
                        Type::Module(path) => {
                            let Some(module) = module_registry.get(path) else {
                                return Vec::new();
                            };
                            let mut items = module
                                .decls
                                .iter_with_name_prefix(&context.prefix)
                                .filter(|item| item.visibility == Visibility::Public)
                                .map(|item| CompletionItem {
                                    label: item.name.to_string(),
                                    detail: Some(display_type(&item.ty)),
                                })
                                .collect::<Vec<_>>();
                            items.sort_by(|left, right| left.label.cmp(&right.label));
                            return items;
                        }
                        Type::Aggregate(aggregate) => {
                            let struct_table = struct_table.get_or_insert_with(|| {
                                completion_struct_table(&typed.module, &module_registry)
                            });
                            let Some(info) = struct_table.get_aggregate(aggregate) else {
                                return Vec::new();
                            };
                            return aggregate_member_completions(
                                &typed.module,
                                &module_registry,
                                info,
                                &context.prefix,
                            );
                        }
                        _ => {}
                    }
                }
            }
            return Vec::new();
        }
        self.local_completions(source, byte_offset, local_prefix)
    }

    fn local_completions(
        &self,
        source: SourceProgram,
        byte_offset: usize,
        local_prefix: Option<String>,
    ) -> Vec<CompletionItem> {
        let Some(prefix) = local_prefix else {
            return Vec::new();
        };
        let typed = full_typed_module_query(self, source);
        for decl in &typed.module.decls {
            if let Decl::Proc(proc) = decl
                && proc.source_name.span.start <= byte_offset
            {
                let mut items = Vec::new();
                for param in &proc.params {
                    if param.binding.name.starts_with(&prefix) {
                        items.push(CompletionItem {
                            label: param.binding.name.clone(),
                            detail: Some(display_type(&param.binding.ty)),
                        });
                    }
                }
                collect_local_completions_from_block(&proc.body, byte_offset, &prefix, &mut items);
                items.sort_by(|left, right| left.label.cmp(&right.label));
                items.dedup_by(|left, right| left.label == right.label);
                if !items.is_empty() {
                    return items;
                }
            }
        }
        Vec::new()
    }

    /// Performs the database `hover_at` operation.
    pub fn hover_at(&self, source_id: SourceId, byte_offset: usize) -> Option<HoverInfo> {
        let source = self.lookup_source(source_id);
        let typed = typed_module_query(self, source);
        for decl in &typed.module.decls {
            match decl {
                Decl::Struct(item)
                    if item.source_name.span.start <= byte_offset
                        && byte_offset < item.source_name.span.end =>
                {
                    return Some(HoverInfo {
                        ty: if matches!(item.kind, AggregateKind::Opaque) {
                            "opaque type".to_string()
                        } else {
                            "type".to_string()
                        },
                        value: None,
                        note: item.note.as_ref().map(|note| note.join("\n")),
                        definition: Some(self.definition_location(
                            item.canonical_path.module.clone(),
                            item.source_name.span,
                        )),
                    });
                }
                Decl::Proc(item)
                    if item.source_name.span.start <= byte_offset
                        && byte_offset < item.source_name.span.end =>
                {
                    return Some(HoverInfo {
                        ty: "proc".to_string(),
                        value: None,
                        note: item.note.as_ref().map(|note| note.join("\n")),
                        definition: Some(self.definition_location(
                            item.canonical_path.module.clone(),
                            item.source_name.span,
                        )),
                    });
                }
                _ => {}
            }
        }
        if let Some(reference) = type_references_query(self, source)
            .iter()
            .find(|reference| {
                reference.span.start <= byte_offset && byte_offset < reference.span.end
            })
        {
            let definition = self.definition_location(
                ModuleKey::SourcePath(source.path(self).into()),
                reference.definition_span,
            );
            let note = self.find_definition_note_at_location(&definition);
            return Some(HoverInfo {
                ty: "type".to_string(),
                value: None,
                note,
                definition: Some(definition),
            });
        }
        for (index, decl) in typed.module.decls.iter().enumerate() {
            if matches!(decl, Decl::Proc(_)) {
                let expr_facts = proc_expr_facts_query(
                    self,
                    source,
                    crate::query_index(index, "IDE procedure declaration"),
                );
                if let Some(fact) = expr_facts
                    .iter()
                    .rev()
                    .find(|fact| fact.span.start <= byte_offset && byte_offset < fact.span.end)
                {
                    let definition = fact.resolved_to.as_ref().map(|resolved| {
                        self.definition_location(
                            resolved.definition_module.clone(),
                            resolved.definition_span,
                        )
                    });
                    let note = definition
                        .as_ref()
                        .and_then(|definition| self.find_definition_note_at_location(definition));
                    return Some(HoverInfo {
                        ty: display_type(&fact.ty),
                        value: fact.const_value.as_ref().map(display_value),
                        note,
                        definition,
                    });
                }
            }
        }
        None
    }

    pub(super) fn lookup_source(&self, source_id: SourceId) -> SourceProgram {
        self.source_programs
            .get(source_id)
            .unwrap_or_else(|| panic!("unknown source id {source_id:?}"))
    }

    fn definition_location(&self, module_key: ModuleKey, span: Span) -> DefinitionLocation {
        if let Some(origin) = self.generated_origin_location(&module_key, span) {
            return origin;
        }
        let source_path = match &module_key {
            ModuleKey::SourcePath(path) => Some(path.to_string()),
            ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => None,
        };
        DefinitionLocation {
            module_key,
            source_path,
            span,
        }
    }

    fn generated_origin_location(
        &self,
        module_key: &ModuleKey,
        span: Span,
    ) -> Option<DefinitionLocation> {
        let ModuleKey::SourcePath(path) = module_key else {
            return None;
        };
        let source_id = self.source_id_for_path(path)?;
        let source = self.lookup_source(source_id);
        let elaborated = elaborated_module_query(self, source);
        let provenance = elaborated
            .module
            .generated_decls
            .iter()
            .find(|decl| {
                (match &decl.head {
                    DeclHead::Struct(item) => item.source_name.span,
                    DeclHead::Protocol(item) => item.source_name.span,
                    DeclHead::Const(item) => item.source_name.span,
                    DeclHead::Proc(item) => item.source_name.span,
                }) == span
            })
            .map(|decl| &decl.provenance)?;
        let source_path = match &provenance.origin_module_key {
            ModuleKey::SourcePath(path) => Some(path.to_string()),
            ModuleKey::Builtin(_) | ModuleKey::Synthetic(_) => None,
        };
        Some(DefinitionLocation {
            module_key: provenance.origin_module_key.clone(),
            source_path,
            span: provenance.origin_span,
        })
    }

    fn find_definition_note_at_location(&self, definition: &DefinitionLocation) -> Option<String> {
        let ModuleKey::SourcePath(path) = &definition.module_key else {
            return None;
        };
        let source_id = self.source_id_for_path(path)?;
        let typed = full_typed_module_query(self, self.lookup_source(source_id));
        find_definition_note(&typed.module, definition.span)
    }
}

fn find_definition_note(module: &SemanticModule, definition: Span) -> Option<String> {
    for decl in &module.decls {
        match decl {
            Decl::Struct(item) if item.source_name.span == definition => {
                return item.note.as_ref().map(|note| note.join("\n"));
            }
            Decl::Const(item) => {
                if item.source_name.span == definition {
                    return item.note.as_ref().map(|note| note.join("\n"));
                }
            }
            Decl::Protocol(item) => {
                if item.source_name.span == definition {
                    return item.note.as_ref().map(|note| note.join("\n"));
                }
                for method in &item.methods {
                    if method.source_name.span == definition {
                        return method.note.as_ref().map(|note| note.join("\n"));
                    }
                }
            }
            Decl::Proc(item) => {
                if item.source_name.span == definition {
                    return item.note.as_ref().map(|note| note.join("\n"));
                }
                for param in &item.params {
                    if param.binding.definition_span == definition {
                        return param.binding.note.as_ref().map(|note| note.join("\n"));
                    }
                }
                if let Some(note) = find_binding_note_in_block(&item.body, definition) {
                    return Some(note);
                }
            }
            Decl::Struct(_) => {}
        }
    }
    None
}

fn find_binding_note_in_block(block: &ysa_sema::Block, definition: Span) -> Option<String> {
    for stmt in &block.statements {
        if let ysa_sema::Stmt::Bind { binding, .. } = stmt
            && binding.definition_span == definition
        {
            return binding.note.as_ref().map(|note| note.join("\n"));
        }
    }
    None
}

fn aggregate_member_completions(
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    info: &StructInfo,
    prefix: &str,
) -> Vec<CompletionItem> {
    let mut items = info
        .fields
        .values()
        .filter(|field| field.name.starts_with(prefix))
        .map(|field| CompletionItem {
            label: field.name.clone(),
            detail: Some(display_type(&field.ty)),
        })
        .collect::<Vec<_>>();
    let local_decls = source_module_decl_table(module);
    let decls = if info.canonical_path.module == module.module_key {
        Some(&local_decls)
    } else {
        module_registry
            .get_by_module_key(&info.canonical_path.module)
            .map(|module| &module.decls)
    };
    if let Some(decls) = decls {
        items.extend(
            decls
                .iter()
                .filter(|member| {
                    member.owner_container_id == info.container_id
                        && member.name.starts_with(prefix)
                        && matches!(member.ty, Type::Proc { .. })
                })
                .map(|member| CompletionItem {
                    label: member.name.to_string(),
                    detail: Some(display_type(&member.ty)),
                }),
        );
    }
    items.sort_by(|left, right| left.label.cmp(&right.label));
    items
}

struct InlayHintCollector<'a> {
    source: &'a str,
    hints: Vec<InlayHint>,
}

impl<'a> SemaVisitor<'a> for InlayHintCollector<'a> {
    fn visit_stmt(&mut self, statement: &'a ysa_sema::Stmt) {
        if let ysa_sema::Stmt::Bind { binding, value, .. } = statement {
            let declaration = self
                .source
                .get(binding.definition_span.end..value.span.start)
                .unwrap_or_default();
            if (declaration.contains("::") || declaration.contains(":="))
                && !matches!(binding.ty, Type::Unknown)
            {
                self.hints.push(InlayHint {
                    position: binding.definition_span.end,
                    label: format!(": {}", display_type(&binding.ty)),
                });
            }
        }
        walk_stmt(self, statement);
    }
}

fn semantic_kind_for_fact(fact: &ysa_sema::ExprFact) -> SemanticTokenKind {
    match (&fact.ty, &fact.const_value) {
        (_, Some(ysa_sema::Value::Type(_))) => SemanticTokenKind::Type,
        (Type::Proc { .. }, _) => SemanticTokenKind::Function,
        _ => SemanticTokenKind::Variable,
    }
}

fn call_context_at(source: &str, byte_offset: usize) -> Option<(usize, usize)> {
    let limit = byte_offset.min(source.len());
    let mut calls = Vec::<(usize, usize)>::new();
    let mut delimiters = Vec::<char>::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut in_comment = false;
    for (offset, character) in source[..limit].char_indices() {
        if in_comment {
            if character == '\n' {
                in_comment = false;
            }
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                in_string = false;
            }
            continue;
        }
        match character {
            ';' => in_comment = true,
            '"' => in_string = true,
            '(' => {
                delimiters.push(character);
                calls.push((offset, 0));
            }
            '[' | '{' => delimiters.push(character),
            ')' => {
                while let Some(delimiter) = delimiters.pop() {
                    if delimiter == '(' {
                        calls.pop();
                        break;
                    }
                }
            }
            ']' => {
                if matches!(delimiters.last(), Some('[')) {
                    delimiters.pop();
                }
            }
            '}' => {
                if matches!(delimiters.last(), Some('{')) {
                    delimiters.pop();
                }
            }
            ',' if matches!(delimiters.last(), Some('(')) => {
                if let Some((_, active)) = calls.last_mut() {
                    *active += 1;
                }
            }
            _ => {}
        }
    }
    calls.last().copied()
}
