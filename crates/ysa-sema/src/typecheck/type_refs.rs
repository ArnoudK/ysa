use super::type_paths::{lower_qualified_type_path, resolve_type_call_display};
use super::types::format_type_syntax;
use super::{
    AggregateType, ContainerId, DeclTable, ModuleKey, ModuleRegistry, StructTable, Type,
    TypeReference, syntax,
};
use crate::StructInfo;

/// Identity and import context of the module whose type references are collected.
#[derive(Clone, Copy)]
pub struct TypeReferenceModule<'a> {
    /// Key of the analysed module; local type references point into its source.
    pub module_key: &'a ModuleKey,
    /// Modules imported by the analysed module, used for qualified type paths.
    pub imports: &'a ModuleRegistry,
}

#[derive(Clone, Copy)]
struct ReferenceLookup<'a> {
    struct_table: &'a StructTable,
    decl_table: &'a DeclTable,
    module: TypeReferenceModule<'a>,
    container_id: ContainerId,
}

impl<'a> ReferenceLookup<'a> {
    fn member_container(self, name: &str) -> Self {
        let container_id = self
            .decl_table
            .resolve_member(self.container_id, name)
            .map_or(self.container_id, |decl| decl.container_id);
        Self {
            container_id,
            ..self
        }
    }

    /// Finds an aggregate's layout entry together with the key of the module whose
    /// source holds its definition span. Aggregates in the local table (including
    /// ones generated into this module from imported templates) are defined here;
    /// every other aggregate is looked up in the module that declares it.
    fn aggregate_info(self, aggregate: &AggregateType) -> Option<(&'a ModuleKey, &'a StructInfo)> {
        if let Some(info) = self.struct_table.get_aggregate(aggregate) {
            return Some((self.module.module_key, info));
        }
        let module = self
            .module
            .imports
            .get_by_module_key(aggregate.module_key.as_ref()?)?;
        module
            .structs
            .get_aggregate(aggregate)
            .map(|info| (&module.module_key, info))
    }

    fn reference_to_type(
        self,
        ty: &Type,
        span: ysa_diagnostics::Span,
        name: String,
    ) -> Option<TypeReference> {
        let Type::Aggregate(aggregate) = ty else {
            return None;
        };
        let (definition_module, info) = self.aggregate_info(aggregate)?;
        Some(TypeReference {
            span,
            name,
            definition_module: definition_module.clone(),
            definition_span: info.definition_span,
        })
    }
}

/// Collects type references of `module` that resolve to local or imported aggregates.
///
/// `decl_table` is the analysed module's own declaration table (built with its
/// real `ModuleId`, with import constants resolved to their modules), and
/// `struct_table` holds only the aggregates declared or generated in that module.
#[must_use]
pub fn collect_type_references(
    module: &syntax::ModuleSyntax,
    struct_table: &StructTable,
    decl_table: &DeclTable,
    reference_module: TypeReferenceModule<'_>,
) -> Vec<TypeReference> {
    let lookup = ReferenceLookup {
        struct_table,
        decl_table,
        module: reference_module,
        container_id: ContainerId(0),
    };
    let mut refs = Vec::new();
    for item in &module.items {
        collect_type_references_from_item(item, lookup, &mut refs);
    }
    refs
}

fn resolve_type_reference(
    ty: &syntax::TypeSyntax,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    match ty {
        syntax::TypeSyntax::Call {
            callee,
            callee_span,
            args,
            span,
            ..
        } => resolve_type_call_reference(ty, callee, *callee_span, args, *span, lookup),
        syntax::TypeSyntax::BuiltinCall { args, .. } => args
            .iter()
            .find_map(|arg| resolve_type_reference_in_expr(arg, lookup)),
        syntax::TypeSyntax::Path { segments, span } => {
            let resolved = lower_qualified_type_path(
                segments,
                lookup.container_id,
                lookup.decl_table,
                lookup.module.module_key,
                lookup.module.imports,
            );
            lookup.reference_to_type(&resolved, *span, format_type_syntax(ty))
        }
        syntax::TypeSyntax::Named { name, span }
            if syntax::BuiltinTypeSyntax::from_name(name).is_none() =>
        {
            resolve_named_type_reference(name, *span, lookup)
        }
        syntax::TypeSyntax::Slice { element, .. }
        | syntax::TypeSyntax::UnknownArray { element, .. }
        | syntax::TypeSyntax::FixedArray { element, .. }
        | syntax::TypeSyntax::Option { inner: element, .. }
        | syntax::TypeSyntax::Pointer {
            pointee: element, ..
        } => resolve_type_reference(element, lookup),
        syntax::TypeSyntax::Proc {
            params,
            return_type,
            ..
        } => params
            .iter()
            .find_map(|param| resolve_type_reference(&param.ty, lookup))
            .or_else(|| {
                return_type
                    .as_ref()
                    .and_then(|ty| resolve_type_reference(ty, lookup))
            }),
        syntax::TypeSyntax::ErrorUnion { error, payload, .. } => {
            resolve_type_reference(error, lookup)
                .or_else(|| resolve_type_reference(payload, lookup))
        }
        _ => None,
    }
}

fn resolve_type_call_reference(
    ty: &syntax::TypeSyntax,
    callee: &[syntax::NameExprSyntax],
    callee_span: ysa_diagnostics::Span,
    args: &[syntax::ExprSyntax],
    span: ysa_diagnostics::Span,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    let display = resolve_type_call_display(
        callee,
        args,
        lookup.container_id,
        lookup.decl_table,
        lookup.module.module_key,
        lookup.module.imports,
    );
    if let Some(info) = lookup.struct_table.get(&display) {
        return Some(TypeReference {
            span,
            name: format_type_syntax(ty),
            definition_module: lookup.module.module_key.clone(),
            definition_span: info.definition_span,
        });
    }
    let callee_ty = if callee.len() == 1 {
        syntax::TypeSyntax::Named {
            name: callee[0].name.clone(),
            span: callee_span,
        }
    } else {
        syntax::TypeSyntax::Path {
            segments: callee.to_vec(),
            span: callee_span,
        }
    };
    resolve_type_reference(&callee_ty, lookup).or_else(|| {
        args.iter()
            .find_map(|arg| resolve_type_reference_in_expr(arg, lookup))
    })
}

fn resolve_named_type_reference(
    name: &str,
    span: ysa_diagnostics::Span,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    let decl = lookup
        .decl_table
        .resolve_in_scope(lookup.container_id, name)?;
    lookup.reference_to_type(&decl.ty, span, name.to_string())
}

fn resolve_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    match expr {
        syntax::ExprSyntax::StructType(members, _) => {
            resolve_struct_type_reference(members, lookup)
        }
        syntax::ExprSyntax::StructValue(ty, fields, _) => {
            resolve_struct_value_reference(ty, fields, lookup)
        }
        syntax::ExprSyntax::FlagsValue(ty, _, _) | syntax::ExprSyntax::Type(ty) => {
            resolve_type_reference(ty, lookup)
        }
        syntax::ExprSyntax::ArrayValue(values, _) => values
            .iter()
            .find_map(|value| resolve_type_reference_in_expr(value, lookup)),
        syntax::ExprSyntax::Call(callee, args, _) => resolve_call_reference(callee, args, lookup),
        syntax::ExprSyntax::TagValue(callee, value, _) => {
            resolve_type_reference_in_expr(callee, lookup).or_else(|| {
                value
                    .as_ref()
                    .and_then(|value| resolve_type_reference_in_expr(value, lookup))
            })
        }
        syntax::ExprSyntax::OrElse(inner, fallback, _)
        | syntax::ExprSyntax::Index(inner, fallback, _)
        | syntax::ExprSyntax::Binary(inner, _, fallback, _)
        | syntax::ExprSyntax::Logical(inner, _, fallback, _) => {
            resolve_pair_reference(inner, fallback, lookup)
        }
        syntax::ExprSyntax::Catch { expr, block, .. } => {
            resolve_catch_reference(expr, block, lookup)
        }
        syntax::ExprSyntax::AddressOf(inner, _)
        | syntax::ExprSyntax::Deref(inner, _)
        | syntax::ExprSyntax::Field(inner, _)
        | syntax::ExprSyntax::Try(inner, _)
        | syntax::ExprSyntax::Neg(inner, _)
        | syntax::ExprSyntax::Not(inner, _)
        | syntax::ExprSyntax::Group(inner, _) => resolve_type_reference_in_expr(inner, lookup),
        syntax::ExprSyntax::SliceRange {
            base, start, end, ..
        } => resolve_slice_range_reference(base, start, end.as_deref(), lookup),
        syntax::ExprSyntax::Name(name)
            if syntax::BuiltinTypeSyntax::from_name(&name.name).is_none() =>
        {
            resolve_named_type_reference(&name.name, name.span, lookup)
        }
        syntax::ExprSyntax::Int(_, _)
        | syntax::ExprSyntax::Float(_, _)
        | syntax::ExprSyntax::Bool(_, _)
        | syntax::ExprSyntax::String(_, _)
        | syntax::ExprSyntax::Name(_)
        | syntax::ExprSyntax::InferredMember(_)
        | syntax::ExprSyntax::Builtin(_)
        | syntax::ExprSyntax::Invalid(_) => None,
    }
}

fn resolve_struct_type_reference(
    members: &[syntax::StructMemberSyntax],
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    members.iter().find_map(|member| match member {
        syntax::StructMemberSyntax::Field(field) => resolve_type_reference(&field.ty, lookup),
        syntax::StructMemberSyntax::Item(_) => None,
    })
}

fn resolve_struct_value_reference(
    ty: &syntax::TypeSyntax,
    fields: &[syntax::StructValueFieldSyntax],
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    resolve_type_reference(ty, lookup).or_else(|| {
        fields
            .iter()
            .find_map(|field| resolve_type_reference_in_expr(&field.value, lookup))
    })
}

fn resolve_call_reference(
    callee: &syntax::ExprSyntax,
    args: &[syntax::ExprSyntax],
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    resolve_type_reference_in_expr(callee, lookup).or_else(|| {
        args.iter()
            .find_map(|arg| resolve_type_reference_in_expr(arg, lookup))
    })
}

fn resolve_pair_reference(
    first: &syntax::ExprSyntax,
    second: &syntax::ExprSyntax,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    resolve_type_reference_in_expr(first, lookup)
        .or_else(|| resolve_type_reference_in_expr(second, lookup))
}

fn resolve_catch_reference(
    expr: &syntax::ExprSyntax,
    block: &syntax::BlockSyntax,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    resolve_type_reference_in_expr(expr, lookup).or_else(|| {
        let mut refs = Vec::new();
        collect_block_type_references(block, lookup, &mut refs);
        refs.into_iter().next()
    })
}

fn resolve_slice_range_reference(
    base: &syntax::ExprSyntax,
    start: &syntax::ExprSyntax,
    end: Option<&syntax::ExprSyntax>,
    lookup: ReferenceLookup<'_>,
) -> Option<TypeReference> {
    resolve_pair_reference(base, start, lookup)
        .or_else(|| end.and_then(|end| resolve_type_reference_in_expr(end, lookup)))
}

fn collect_type_references_from_item(
    item: &syntax::ItemSyntax,
    lookup: ReferenceLookup<'_>,
    refs: &mut Vec<TypeReference>,
) {
    match item {
        syntax::ItemSyntax::Public { item, .. } => {
            collect_type_references_from_item(item, lookup, refs);
        }
        syntax::ItemSyntax::Test(_)
        | syntax::ItemSyntax::Error(_)
        | syntax::ItemSyntax::Opaque(_)
        | syntax::ItemSyntax::Union(_) => {}
        syntax::ItemSyntax::Directive(item) => {
            collect_type_reference_in_expr(&item.expr, lookup, refs);
        }
        syntax::ItemSyntax::Struct(item) => {
            collect_type_references_from_struct_members(
                &item.members,
                lookup.member_container(&item.name),
                refs,
            );
        }
        syntax::ItemSyntax::Tag(item) => {
            if let Some(reference) = item
                .repr
                .as_ref()
                .and_then(|repr| resolve_type_reference(repr, lookup))
            {
                refs.push(reference);
            }
            collect_type_references_from_fields(&item.variants, lookup, refs);
        }
        syntax::ItemSyntax::Flags(item) => {
            if let Some(reference) = resolve_type_reference(&item.backing, lookup) {
                refs.push(reference);
            }
        }
        syntax::ItemSyntax::Protocol(item) => {
            let nested = lookup.member_container(&item.name);
            for method in &item.methods {
                collect_type_references_from_proc_signature(method, nested, refs);
            }
        }
        syntax::ItemSyntax::Const(item) => {
            collect_type_reference_in_expr(&item.value, lookup, refs);
        }
        syntax::ItemSyntax::Proc(item) => {
            collect_type_references_from_proc_signature(item, lookup, refs);
            collect_block_type_references(&item.body, lookup, refs);
        }
    }
}

fn collect_type_references_from_struct_members(
    members: &[syntax::StructMemberSyntax],
    lookup: ReferenceLookup<'_>,
    refs: &mut Vec<TypeReference>,
) {
    for member in members {
        match member {
            syntax::StructMemberSyntax::Field(field) => {
                if let Some(reference) = resolve_type_reference(&field.ty, lookup) {
                    refs.push(reference);
                }
            }
            syntax::StructMemberSyntax::Item(item) => {
                collect_type_references_from_item(item, lookup, refs);
            }
        }
    }
}

fn collect_type_references_from_fields(
    fields: &[syntax::FieldSyntax],
    lookup: ReferenceLookup<'_>,
    refs: &mut Vec<TypeReference>,
) {
    for field in fields {
        if let Some(reference) = resolve_type_reference(&field.ty, lookup) {
            refs.push(reference);
        }
    }
}

fn collect_type_reference_in_expr(
    expr: &syntax::ExprSyntax,
    lookup: ReferenceLookup<'_>,
    refs: &mut Vec<TypeReference>,
) {
    if let Some(reference) = resolve_type_reference_in_expr(expr, lookup) {
        refs.push(reference);
    }
}

fn collect_type_references_from_proc_signature(
    item: &syntax::ProcSyntax,
    lookup: ReferenceLookup<'_>,
    refs: &mut Vec<TypeReference>,
) {
    for param in &item.params {
        if let Some(reference) = resolve_type_reference(&param.ty, lookup) {
            refs.push(reference);
        }
    }
    if let Some(return_type) = &item.return_type
        && let Some(reference) = resolve_type_reference(return_type, lookup)
    {
        refs.push(reference);
    }
}

fn collect_block_type_references(
    block: &syntax::BlockSyntax,
    lookup: ReferenceLookup<'_>,
    refs: &mut Vec<TypeReference>,
) {
    let mut collector = BlockTypeReferenceCollector { lookup, refs };
    syntax::syntax_visit::walk_block(&mut collector, block);
}

struct BlockTypeReferenceCollector<'a, 'refs> {
    lookup: ReferenceLookup<'a>,
    refs: &'refs mut Vec<TypeReference>,
}

impl<'syntax> syntax::syntax_visit::SyntaxVisitor<'syntax> for BlockTypeReferenceCollector<'_, '_> {
    fn visit_stmt(&mut self, statement: &'syntax syntax::StmtSyntax) {
        match statement {
            syntax::StmtSyntax::Binding(binding) => {
                if let Some(ty) = &binding.ty
                    && let Some(reference) = resolve_type_reference(ty, self.lookup)
                {
                    self.refs.push(reference);
                }
            }
            syntax::StmtSyntax::Match(match_stmt) => {
                if let Some(reference) =
                    resolve_type_reference_in_expr(&match_stmt.value, self.lookup)
                {
                    self.refs.push(reference);
                }
                for arm in &match_stmt.arms {
                    syntax::syntax_visit::walk_block(self, &arm.block);
                }
            }
            syntax::StmtSyntax::Give {
                value: Some(value), ..
            } => {
                if let Some(reference) = resolve_type_reference_in_expr(value, self.lookup) {
                    self.refs.push(reference);
                }
            }
            syntax::StmtSyntax::For(for_stmt) => {
                match &for_stmt.source {
                    syntax::ForSourceSyntax::Expr(expr) => {
                        if let Some(reference) = resolve_type_reference_in_expr(expr, self.lookup) {
                            self.refs.push(reference);
                        }
                    }
                    syntax::ForSourceSyntax::Range { start, end, .. } => {
                        if let Some(reference) = resolve_type_reference_in_expr(start, self.lookup)
                        {
                            self.refs.push(reference);
                        }
                        if let Some(reference) = resolve_type_reference_in_expr(end, self.lookup) {
                            self.refs.push(reference);
                        }
                    }
                }
                syntax::syntax_visit::walk_block(self, &for_stmt.body);
            }
            _ => {}
        }
    }
}
