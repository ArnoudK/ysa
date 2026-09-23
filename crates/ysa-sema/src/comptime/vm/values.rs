use crate::MatchPattern;
use crate::comptime::{
    CanonicalPath, ComptimeFrame, ComptimeValue, ComptimeVm, ContainerId, Diagnostic, Span, Type,
    comptime_tag_name, comptime_value_from_semantic_value, resolve_named_comptime_value,
};
use std::collections::HashMap;

impl ComptimeVm<'_, '_> {
    pub(super) fn resolve_name_in_frame(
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

    pub(super) fn resolve_module_member_value(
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

    pub(super) fn compare_eq(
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

    pub(super) fn contextualize_comptime_value(
        value: ComptimeValue,
        expected: &Type,
    ) -> ComptimeValue {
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
}
