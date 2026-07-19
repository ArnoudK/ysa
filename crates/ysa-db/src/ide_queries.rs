//! Database-facing definition, completion, and hover queries.
use ysa_diagnostics::Span;
use ysa_sema::{Decl, DeclHead, ModuleKey, Type, Visibility};

use super::{
    CompletionItem, Database, DefinitionLocation, HoverInfo, SourceId, SourceProgram,
    builtin_completions, builtin_prefix_at, collect_local_completions_from_block,
    completion_struct_table, display_type, display_value, elaborated_module_query,
    expected_type_for_inferred_member, final_typed_module_query, find_definition_note,
    full_typed_module_query, identifier_prefix_at, imported_module_registry_query,
    inferred_member_prefix_at, is_member_name_at, member_completion_context, proc_expr_facts_query,
    resolved_expr_at, tag_variant_completions, type_references_query, typed_module_query,
};

impl Database {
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
            return Some(
                self.definition_location(current_module.clone(), reference.definition_span),
            );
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
            return Some(
                self.definition_location(current_module.clone(), reference.definition_span),
            );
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
                            let mut fields = info.fields.values().collect::<Vec<_>>();
                            fields.sort_by(|left, right| left.name.cmp(&right.name));
                            return fields
                                .into_iter()
                                .filter(|field| field.name.starts_with(&context.prefix))
                                .map(|field| CompletionItem {
                                    label: field.name.clone(),
                                    detail: Some(display_type(&field.ty)),
                                })
                                .collect();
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
                        ty: "type".to_string(),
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
