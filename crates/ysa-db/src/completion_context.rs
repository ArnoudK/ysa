//! Computes local, member, and inferred-member completion contexts.

use ysa_sema::{Decl, Expr, ModuleRegistry, SemanticModule, Stmt, StructTable, Type};

use super::{CompletionItem, display_type};

pub(super) fn collect_local_completions_from_block(
    block: &ysa_sema::Block,
    byte_offset: usize,
    prefix: &str,
    items: &mut Vec<CompletionItem>,
) {
    for statement in &block.statements {
        match statement {
            Stmt::Bind { binding, .. } if binding.definition_span.start < byte_offset => {
                if binding.name.starts_with(prefix) {
                    items.push(CompletionItem {
                        label: binding.name.clone(),
                        detail: Some(display_type(&binding.ty)),
                    });
                }
            }
            Stmt::For(statement) if statement.span.start < byte_offset => {
                for binding in &statement.bindings {
                    if binding.definition_span.start < byte_offset
                        && binding.name.starts_with(prefix)
                    {
                        items.push(CompletionItem {
                            label: binding.name.clone(),
                            detail: Some(display_type(&binding.ty)),
                        });
                    }
                }
                collect_local_completions_from_block(&statement.body, byte_offset, prefix, items);
            }
            Stmt::While(statement) if statement.span.start < byte_offset => {
                collect_local_completions_from_block(&statement.body, byte_offset, prefix, items);
            }
            Stmt::Match { arms, span, .. } if span.start < byte_offset => {
                for arm in arms {
                    collect_match_pattern_completion(&arm.pattern, byte_offset, prefix, items);
                    collect_local_completions_from_block(&arm.block, byte_offset, prefix, items);
                }
            }
            Stmt::Defer { block, .. } => {
                collect_local_completions_from_block(block, byte_offset, prefix, items);
            }
            Stmt::Asm(_)
            | Stmt::Bind { .. }
            | Stmt::For(_)
            | Stmt::While(_)
            | Stmt::Match { .. }
            | Stmt::Assign { .. }
            | Stmt::Break { .. }
            | Stmt::Continue { .. }
            | Stmt::Give { .. }
            | Stmt::Return { .. }
            | Stmt::Discard(_)
            | Stmt::Expr(_) => {}
        }
    }
}

pub(super) fn collect_match_pattern_completion(
    pattern: &ysa_sema::MatchPattern,
    byte_offset: usize,
    prefix: &str,
    items: &mut Vec<CompletionItem>,
) {
    match pattern {
        ysa_sema::MatchPattern::Binding(binding) => {
            if binding.definition_span.start < byte_offset && binding.name.starts_with(prefix) {
                items.push(CompletionItem {
                    label: binding.name.clone(),
                    detail: Some(display_type(&binding.ty)),
                });
            }
        }
        ysa_sema::MatchPattern::TagVariant {
            payload: Some(payload),
            ..
        }
        | ysa_sema::MatchPattern::OptionSome { payload, .. } => {
            collect_match_pattern_completion(payload, byte_offset, prefix, items);
        }
        ysa_sema::MatchPattern::Struct { fields, .. } => {
            for field in fields {
                collect_match_pattern_completion(&field.pattern, byte_offset, prefix, items);
            }
        }
        ysa_sema::MatchPattern::Wildcard(_)
        | ysa_sema::MatchPattern::Int(_, _)
        | ysa_sema::MatchPattern::IntRange { .. }
        | ysa_sema::MatchPattern::Bool(_, _)
        | ysa_sema::MatchPattern::String(_, _)
        | ysa_sema::MatchPattern::TagVariant { payload: None, .. }
        | ysa_sema::MatchPattern::OptionNone(_) => {}
    }
}

pub(super) fn expected_type_for_inferred_member(
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    for decl in &module.decls {
        let Decl::Proc(proc) = decl else {
            continue;
        };
        if let Some(ty) = expected_type_for_inferred_member_in_block(
            &proc.body,
            &proc.return_type,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ) {
            return Some(ty);
        }
    }
    None
}

pub(super) fn expected_type_for_inferred_member_in_block<'a>(
    block: &'a ysa_sema::Block,
    return_type: &'a Type,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    for statement in &block.statements {
        if let Some(ty) = expected_type_for_statement(
            statement,
            return_type,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ) {
            return Some(ty);
        }
    }
    None
}

#[expect(
    clippy::too_many_lines,
    reason = "expected-type rules are enumerated per statement kind"
)]
fn expected_type_for_statement(
    statement: &Stmt,
    return_type: &Type,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    match statement {
        Stmt::Bind { binding, value, .. } => {
            if let Some(ty) = expected_type_for_value(
                value,
                &binding.ty,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::Assign { target, value, .. } => {
            if let Some(ty) = expected_type_for_value(
                value,
                &target.ty,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::Return {
            value: Some(value), ..
        } => {
            if let Some(ty) = expected_type_for_value(
                value,
                return_type,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::For(statement) => {
            if let Some(ty) = expected_type_in_nested_block(
                &statement.body,
                return_type,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::While(statement) => {
            if let Some(ty) = expected_type_in_nested_block(
                &statement.body,
                return_type,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::Match { value, arms, .. } => {
            if let Some(ty) = expected_type_for_match_arms(
                value,
                arms,
                return_type,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::Defer { block, .. } => {
            if let Some(ty) = expected_type_in_nested_block(
                block,
                return_type,
                module,
                module_registry,
                struct_table,
                byte_offset,
            ) {
                return Some(ty);
            }
        }
        Stmt::Give {
            value: Some(value), ..
        }
        | Stmt::Discard(value)
        | Stmt::Expr(value) => {
            return expected_type_for_inferred_member_in_expr(
                value,
                module,
                module_registry,
                struct_table,
                byte_offset,
            );
        }
        Stmt::Asm(_)
        | Stmt::Give { value: None, .. }
        | Stmt::Return { value: None, .. }
        | Stmt::Break { .. }
        | Stmt::Continue { .. } => {}
    }
    None
}

fn expected_type_for_match_arms(
    value: &Expr,
    arms: &[ysa_sema::MatchArm],
    return_type: &Type,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    for arm in arms {
        if pattern_contains_offset(&arm.pattern, byte_offset) && !matches!(value.ty, Type::Unknown)
        {
            return Some(value.ty.clone());
        }
        if let Some(guard) = &arm.guard
            && guard.span.start <= byte_offset
            && byte_offset <= guard.span.end
        {
            return Some(Type::Bool);
        }
        if let Some(ty) = expected_type_for_inferred_member_in_block(
            &arm.block,
            return_type,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ) {
            return Some(ty);
        }
    }
    None
}

fn expected_type_for_value(
    value: &Expr,
    contextual_type: &Type,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    expected_type_for_inferred_member_in_expr(
        value,
        module,
        module_registry,
        struct_table,
        byte_offset,
    )
    .or_else(|| {
        (value.span.start <= byte_offset
            && byte_offset <= value.span.end
            && !matches!(contextual_type, Type::Unknown))
        .then(|| contextual_type.clone())
    })
}

fn expected_type_in_nested_block(
    block: &ysa_sema::Block,
    return_type: &Type,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    expected_type_for_inferred_member_in_block(
        block,
        return_type,
        module,
        module_registry,
        struct_table,
        byte_offset,
    )
}

pub(super) fn pattern_contains_offset(
    pattern: &ysa_sema::MatchPattern,
    byte_offset: usize,
) -> bool {
    match pattern {
        ysa_sema::MatchPattern::TagVariant { span, .. }
        | ysa_sema::MatchPattern::OptionSome { span, .. }
        | ysa_sema::MatchPattern::Struct { span, .. }
        | ysa_sema::MatchPattern::Wildcard(span)
        | ysa_sema::MatchPattern::Int(_, span)
        | ysa_sema::MatchPattern::Bool(_, span)
        | ysa_sema::MatchPattern::String(_, span)
        | ysa_sema::MatchPattern::OptionNone(span)
        | ysa_sema::MatchPattern::IntRange { span, .. } => {
            span.start <= byte_offset && byte_offset <= span.end
        }
        ysa_sema::MatchPattern::Binding(binding) => {
            binding.definition_span.start <= byte_offset
                && byte_offset <= binding.definition_span.end
        }
    }
}

pub(super) fn expected_type_for_inferred_member_in_expr(
    expr: &Expr,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    match &expr.kind {
        ysa_sema::ExprKind::StructValueLiteral(_) => expected_struct_literal_member_type(
            expr,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ),
        ysa_sema::ExprKind::Call(_, _) => {
            expected_call_member_type(expr, module, module_registry, struct_table, byte_offset)
        }
        ysa_sema::ExprKind::TagValueLiteral {
            value: Some(value), ..
        }
        | ysa_sema::ExprKind::ErrorUnionOk(value)
        | ysa_sema::ExprKind::ErrorUnionErr(value)
        | ysa_sema::ExprKind::OptionSome(value)
        | ysa_sema::ExprKind::AddressOf(value)
        | ysa_sema::ExprKind::Not(value)
        | ysa_sema::ExprKind::Deref(value)
        | ysa_sema::ExprKind::Try(value)
        | ysa_sema::ExprKind::ProtocolObject { object: value, .. }
        | ysa_sema::ExprKind::ProtocolMethod { object: value, .. }
        | ysa_sema::ExprKind::Field(value, _) => expected_type_for_inferred_member_in_expr(
            value,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ),
        ysa_sema::ExprKind::SliceIndex(base, index) => expected_type_for_inferred_member_in_expr(
            base,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
        .or_else(|| {
            expected_type_for_inferred_member_in_expr(
                index,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::SliceRange { .. } => expected_slice_range_member_type(
            expr,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ),
        ysa_sema::ExprKind::Binary(left, _, right)
        | ysa_sema::ExprKind::Logical(left, _, right)
        | ysa_sema::ExprKind::Compare(left, _, right)
        | ysa_sema::ExprKind::OrElse(left, right) => expected_type_for_inferred_member_in_expr(
            left,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
        .or_else(|| {
            expected_type_for_inferred_member_in_expr(
                right,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::Catch { expr, block, .. } => expected_catch_member_type(
            expr,
            block,
            module,
            module_registry,
            struct_table,
            byte_offset,
        ),
        ysa_sema::ExprKind::ArrayValueLiteral(values) => values.iter().find_map(|value| {
            expected_type_for_inferred_member_in_expr(
                value,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        }),
        ysa_sema::ExprKind::Int(_)
        | ysa_sema::ExprKind::Float(_)
        | ysa_sema::ExprKind::Bool(_)
        | ysa_sema::ExprKind::String(_)
        | ysa_sema::ExprKind::StructTypeLiteral(_)
        | ysa_sema::ExprKind::TagValueLiteral { value: None, .. }
        | ysa_sema::ExprKind::OptionNone
        | ysa_sema::ExprKind::Name(_)
        | ysa_sema::ExprKind::InferredMember(_)
        | ysa_sema::ExprKind::Builtin(_) => None,
    }
}

fn expected_catch_member_type(
    expr: &Expr,
    block: &ysa_sema::Block,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    expected_type_for_inferred_member_in_expr(
        expr,
        module,
        module_registry,
        struct_table,
        byte_offset,
    )
    .or_else(|| {
        expected_type_for_inferred_member_in_block(
            block,
            &Type::Unknown,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
    })
}

fn expected_slice_range_member_type(
    expr: &Expr,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    let ysa_sema::ExprKind::SliceRange { base, start, end } = &expr.kind else {
        return None;
    };
    expected_type_for_inferred_member_in_expr(
        base,
        module,
        module_registry,
        struct_table,
        byte_offset,
    )
    .or_else(|| {
        expected_type_for_inferred_member_in_expr(
            start,
            module,
            module_registry,
            struct_table,
            byte_offset,
        )
    })
    .or_else(|| {
        end.as_deref().and_then(|end| {
            expected_type_for_inferred_member_in_expr(
                end,
                module,
                module_registry,
                struct_table,
                byte_offset,
            )
        })
    })
}

fn expected_struct_literal_member_type(
    expr: &Expr,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    let ysa_sema::ExprKind::StructValueLiteral(fields) = &expr.kind else {
        return None;
    };
    let aggregate = match &expr.ty {
        Type::Aggregate(aggregate) => Some(aggregate),
        _ => None,
    };
    for field in fields {
        if field.value.span.start <= byte_offset && byte_offset <= field.value.span.end {
            if let Some(aggregate) = aggregate
                && let Some(info) = struct_table.get_aggregate(aggregate)
                && let Some(expected_field) = info.fields.get(&field.name)
            {
                return Some(expected_field.ty.clone());
            }
            return expected_type_for_inferred_member_in_expr(
                &field.value,
                module,
                module_registry,
                struct_table,
                byte_offset,
            );
        }
    }
    None
}

fn expected_call_member_type(
    expr: &Expr,
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    struct_table: &StructTable,
    byte_offset: usize,
) -> Option<Type> {
    let ysa_sema::ExprKind::Call(callee, args) = &expr.kind else {
        return None;
    };
    for (index, arg) in args.iter().enumerate() {
        if arg.span.start <= byte_offset && byte_offset <= arg.span.end {
            if let Some(param_ty) = call_param_type(module, module_registry, expr, callee, index) {
                return Some(param_ty);
            }
            return expected_type_for_inferred_member_in_expr(
                arg,
                module,
                module_registry,
                struct_table,
                byte_offset,
            );
        }
    }
    expected_type_for_inferred_member_in_expr(
        callee,
        module,
        module_registry,
        struct_table,
        byte_offset,
    )
}

pub(super) fn call_param_type(
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
    call: &Expr,
    callee: &Expr,
    index: usize,
) -> Option<Type> {
    if let Type::Proc { params, .. } = &callee.ty {
        return params.get(index).map(|param| param.ty.clone());
    }
    let resolved = call.resolved_to.as_ref().or(callee.resolved_to.as_ref())?;
    if let Some(path) = &resolved.canonical_path {
        if let Some(decl_id) = resolved.decl_id
            && let Some(ty) = module_registry
                .get_by_module_key(&path.module)
                .and_then(|module| module.proc_heads.get(decl_id))
                .and_then(|proc| proc.params.get(index))
                .map(|param| param.binding.ty.clone())
        {
            return Some(ty);
        }
        return module
            .decls
            .iter()
            .find_map(|decl| match decl {
                Decl::Proc(proc) if &proc.canonical_path == path => proc.params.get(index),
                _ => None,
            })
            .map(|param| param.binding.ty.clone());
    }
    module
        .decls
        .iter()
        .find_map(|decl| match decl {
            Decl::Proc(proc) if proc.source_name.span == resolved.definition_span => {
                proc.params.get(index)
            }
            _ => None,
        })
        .map(|param| param.binding.ty.clone())
}

pub(super) fn completion_struct_table(
    module: &SemanticModule,
    module_registry: &ModuleRegistry,
) -> StructTable {
    let mut imported = StructTable::default();
    imported.extend_from_module_registry(module_registry);
    let mut table = ysa_sema::struct_table_from_decls_with_imports(module.decls.iter(), &imported);
    table.extend_from(&imported);
    table
}

pub(super) fn tag_variant_completions(
    struct_table: &StructTable,
    expected_ty: &Type,
    prefix: &str,
) -> Vec<CompletionItem> {
    let Type::Aggregate(aggregate) = expected_ty else {
        return Vec::new();
    };
    let Some(info) = struct_table.get_aggregate(aggregate) else {
        return Vec::new();
    };
    if !matches!(info.kind, ysa_sema::AggregateKind::Tag(_)) {
        return Vec::new();
    }
    let mut variants = info.fields.values().collect::<Vec<_>>();
    variants.sort_by(|left, right| left.name.cmp(&right.name));
    variants
        .into_iter()
        .filter(|field| field.name.starts_with(prefix))
        .map(|field| CompletionItem {
            label: format!(".{}", field.name),
            detail: Some(display_type(&field.ty)),
        })
        .collect()
}

pub(super) struct MemberCompletionContext {
    pub(super) base_start: usize,
    pub(super) base_end: usize,
    pub(super) prefix: String,
}

pub(super) fn identifier_prefix_at(text: &str, byte_offset: usize) -> Option<String> {
    let offset = byte_offset.min(text.len());
    let mut start = offset;
    while start > 0 {
        let ch = text[..start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        start -= ch.len_utf8();
    }
    (start < offset).then(|| text[start..offset].to_string())
}

pub(super) fn builtin_prefix_at(text: &str, byte_offset: usize) -> Option<String> {
    let offset = byte_offset.min(text.len());
    let mut start = offset;
    while start > 0 {
        let ch = text[..start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        start -= ch.len_utf8();
    }
    if start == 0 || text[..start].chars().next_back()? != '@' {
        return None;
    }
    Some(text[start..offset].to_string())
}

pub(super) fn inferred_member_prefix_at(text: &str, byte_offset: usize) -> Option<String> {
    let offset = byte_offset.min(text.len());
    let mut prefix_start = offset;
    while prefix_start > 0 {
        let ch = text[..prefix_start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        prefix_start -= ch.len_utf8();
    }
    if prefix_start == 0 || text[..prefix_start].chars().next_back()? != '.' {
        return None;
    }
    let dot = prefix_start - '.'.len_utf8();
    if dot > 0 {
        let before_dot = text[..dot].chars().next_back()?;
        if is_identifier_char(before_dot) {
            return None;
        }
    }
    Some(text[prefix_start..offset].to_string())
}

pub(super) fn member_completion_context(
    text: &str,
    byte_offset: usize,
) -> Option<MemberCompletionContext> {
    let offset = byte_offset.min(text.len());
    let mut prefix_start = offset;
    while prefix_start > 0 {
        let ch = text[..prefix_start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        prefix_start -= ch.len_utf8();
    }
    if prefix_start == 0 || text[..prefix_start].chars().next_back()? != '.' {
        return None;
    }
    let dot = prefix_start - '.'.len_utf8();
    let mut base_start = dot;
    while base_start > 0 {
        let ch = text[..base_start].chars().next_back()?;
        if !is_identifier_char(ch) {
            break;
        }
        base_start -= ch.len_utf8();
    }
    if base_start == dot {
        return None;
    }
    Some(MemberCompletionContext {
        base_start,
        base_end: dot,
        prefix: text[prefix_start..offset].to_string(),
    })
}

pub(super) fn is_identifier_char(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}
