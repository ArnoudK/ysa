use super::{VmExit, VmResult};
use crate::MatchPattern;
use crate::comptime::{
    CanonicalPath, ComptimeExprIr, ComptimeFrame, ComptimeValue, ComptimeVm, ContainerId,
    Diagnostic, Span, Type, VmEffect, builtin_named_comptime_value, comptime_tag_name,
};
use std::collections::HashMap;

impl ComptimeVm<'_, '_> {
    pub(super) fn resolve_name_in_frame(
        &mut self,
        name: &str,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        if let Some(value) = frame.locals.get(name) {
            return Ok(value.clone());
        }
        let envs = self.module_envs;
        let env = envs.get(&frame.scope_module).ok_or_else(|| {
            self.failure(
                &frame.scope_module,
                span,
                "compiler could not find the compile-time module environment",
            )
        })?;
        if let Some(member) = env
            .decl_table
            .resolve_in_scope(frame.scope_container_id, name)
        {
            return self.resolve_decl_value(member, span, frame, effects);
        }
        builtin_named_comptime_value(name).ok_or_else(|| {
            self.diagnostics.push(
                Diagnostic::unknown_binding(name, Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            VmExit::Abort
        })
    }

    pub(super) fn resolve_module_member_value(
        &mut self,
        path: &CanonicalPath,
        field: &str,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let envs = self.module_envs;
        let Some(env) = envs.get(&path.module) else {
            self.diagnostics.push(
                Diagnostic::unknown_module(path.module.display(), Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        let Some(member) = env.decl_table.resolve_member(ContainerId(0), field) else {
            self.diagnostics.push(
                Diagnostic::module_member_missing(path.module.display(), field, Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        self.resolve_decl_value(member, span, frame, effects)
    }

    pub(super) fn resolve_aggregate_member_value(
        &mut self,
        aggregate: crate::AggregateType,
        field: &str,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let envs = self.module_envs;
        let env = envs
            .get(aggregate.module_key.as_ref().ok_or_else(|| {
                self.failure(
                    &frame.scope_module,
                    span,
                    format!("unresolved compile-time aggregate `{}`", aggregate.name),
                )
            })?)
            .ok_or_else(|| {
                self.failure(
                    &frame.scope_module,
                    span,
                    "compiler could not find the aggregate's declaring module",
                )
            })?;
        let owner = env.decl_table.get_by_id(aggregate.decl_id).ok_or_else(|| {
            self.failure(
                &frame.scope_module,
                span,
                "compiler could not find the aggregate declaration",
            )
        })?;
        if let Some(member) = env.decl_table.resolve_member(owner.container_id, field) {
            return self.resolve_decl_value(member, span, frame, effects);
        }
        let is_variant = env.declared.source_heads.iter().any(|head| {
            matches!(head, crate::DeclHead::Struct(item)
                if item.decl_id == aggregate.decl_id
                    && matches!(item.kind, crate::AggregateKind::Tag(_))
                    && item.fields.iter().any(|variant| variant.name == field))
        });
        if is_variant {
            Ok(ComptimeValue::Variant {
                tag: aggregate,
                name: field.to_string(),
                payload: None,
            })
        } else {
            self.diagnostics.push(
                Diagnostic::unknown_struct_field(aggregate.name.as_ref(), field, Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            Err(VmExit::Abort)
        }
    }

    pub(super) fn eval_variant(
        &mut self,
        owner: &ComptimeExprIr,
        name: &str,
        payload: Option<&ComptimeExprIr>,
        span: Span,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let ComptimeValue::Type(Type::Aggregate(tag)) = self.eval_expr(owner, frame, effects)?
        else {
            self.diagnostics.push(
                Diagnostic::invalid_tag_construction(Some(span))
                    .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        let ComptimeValue::Variant { tag, name, .. } =
            self.resolve_aggregate_member_value(tag, name, span, frame, effects)?
        else {
            return Err(self.failure(
                &frame.scope_module,
                span,
                format!("`{name}` is not a tag variant"),
            ));
        };
        let payload = match payload {
            Some(payload) => Some(Box::new(self.eval_expr(payload, frame, effects)?)),
            None => None,
        };
        self.contextualize_variant(tag, name, payload, frame, effects)
    }

    pub(super) fn compare_eq(
        &mut self,
        lhs: &ComptimeValue,
        rhs: &ComptimeValue,
        span: Span,
    ) -> VmResult<ComptimeValue> {
        let result = match (lhs, rhs) {
            (ComptimeValue::Bool(lhs), ComptimeValue::Bool(rhs)) => Some(lhs == rhs),
            (ComptimeValue::Type(lhs), ComptimeValue::Type(rhs)) => Some(lhs == rhs),
            (ComptimeValue::String(lhs), ComptimeValue::String(rhs))
            | (ComptimeValue::Enum(lhs), ComptimeValue::Enum(rhs)) => Some(lhs == rhs),
            _ => match (comptime_tag_name(lhs), comptime_tag_name(rhs)) {
                (Some(lhs), Some(rhs)) => Some(lhs == rhs),
                _ => None,
            },
        };

        if let Some(value) = result {
            Ok(ComptimeValue::Bool(value))
        } else {
            self.diagnostics
                .push(Diagnostic::comptime_equality_type_mismatch(Some(span)));
            Err(VmExit::Abort)
        }
    }

    pub(super) fn match_pattern(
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
                value.as_integer().is_some_and(|actual| actual == *expected)
            }
            MatchPattern::IntRange {
                start,
                end,
                inclusive,
                ..
            } => value.as_integer().is_some_and(|actual| {
                actual >= *start && (actual < *end || (*inclusive && actual == *end))
            }),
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
                    (
                        "ok",
                        ComptimeValue::ErrorUnion {
                            is_error: false,
                            value,
                            ..
                        },
                    )
                    | (
                        "err",
                        ComptimeValue::ErrorUnion {
                            is_error: true,
                            value,
                            ..
                        },
                    ) => Some(value.as_ref()),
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
}
