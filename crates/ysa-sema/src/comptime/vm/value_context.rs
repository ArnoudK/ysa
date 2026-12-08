//! Apply the compiler's declared value types to compile-time aggregate values.

use super::{VmExit, VmResult};
use crate::comptime::{
    AggregateKind, AggregateType, ComptimeExprIr, ComptimeFrame, ComptimeTypeIr, ComptimeValue,
    ComptimeVm, DeclHead, Diagnostic, FieldDecl, StructDecl, Type, VmEffect, lower_comptime_type,
    type_syntax_from_semantic_type,
};

fn same_aggregate(head: &StructDecl, aggregate: &AggregateType) -> bool {
    let candidate = AggregateType {
        decl_id: head.decl_id,
        module_key: Some(head.canonical_path.module.clone()),
        generated_identity: head.generated_identity.clone(),
        name: head.name.clone().into(),
    };
    candidate
        .resolved_key()
        .is_some_and(|key| Some(key) == aggregate.resolved_key())
}

impl ComptimeVm<'_, '_> {
    pub(super) fn eval_struct_value(
        &mut self,
        ty: &ComptimeTypeIr,
        fields: &[(String, ComptimeExprIr)],
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let ty = self.lower_type_in_frame(ty, frame, effects)?;
        let fields = fields
            .iter()
            .map(|(name, value)| Ok((name.clone(), self.eval_expr(value, frame, effects)?)))
            .collect::<VmResult<Vec<_>>>()?;
        self.contextualize_comptime_value(ComptimeValue::StructValue(fields), &ty, frame, effects)
    }

    pub(super) fn contextualize_comptime_value(
        &mut self,
        value: ComptimeValue,
        expected: &Type,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        match (expected, value) {
            (expected, ComptimeValue::Int { value, ty })
                if crate::integer::layout(expected).is_some() =>
            {
                if ty != *expected && ty != Type::ConstInt {
                    self.diagnostics.push(Diagnostic::compile_error(
                        format!("compile-time integer value of type `{}` requires an explicit cast to `{}`", ty.display(), expected.display()), Some(frame.call_span),
                    ).with_source_path(frame.scope_module.display()));
                    return Err(VmExit::Abort);
                }
                let value = crate::integer::cast(expected, &ty, value)
                    .map_err(|error| self.integer_error(error, expected, frame.call_span))?;
                Ok(ComptimeValue::Int {
                    value,
                    ty: expected.clone(),
                })
            }
            (Type::ErrorUnion { .. }, value) => {
                self.wrap_error_union(value, expected, frame, effects)
            }
            (Type::Aggregate(aggregate), ComptimeValue::StructValue(fields)) => {
                self.contextualize_struct(fields, aggregate, frame, effects)
            }
            (_, ComptimeValue::Variant { tag, name, payload }) => {
                self.contextualize_variant(tag, name, payload, frame, effects)
            }
            (
                Type::FixedArray { element, .. } | Type::Slice { element, .. },
                ComptimeValue::Array(values),
            ) => values
                .into_iter()
                .map(|value| self.contextualize_comptime_value(value, element, frame, effects))
                .collect::<VmResult<Vec<_>>>()
                .map(ComptimeValue::Array),
            (Type::Option(payload), ComptimeValue::OptionSome(value)) => {
                Ok(ComptimeValue::OptionSome(Box::new(
                    self.contextualize_comptime_value(*value, payload, frame, effects)?,
                )))
            }
            (expected, ComptimeValue::Int { .. }) => {
                self.diagnostics.push(
                    Diagnostic::compile_error(
                        format!(
                            "compile-time integer value cannot initialize `{}`",
                            expected.display()
                        ),
                        Some(frame.call_span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                Err(VmExit::Abort)
            }
            (_, value) => Ok(value),
        }
    }

    fn wrap_error_union(
        &mut self,
        value: ComptimeValue,
        expected: &Type,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        if matches!(&value, ComptimeValue::ErrorUnion { ty, .. } if ty == expected) {
            return Ok(value);
        }
        let Type::ErrorUnion { error, payload } = expected else {
            return Err(self.failure(
                &frame.scope_module,
                frame.proc_head.source_name.span,
                "compiler attempted to wrap a compile-time value in a non-error-union type",
            ));
        };
        let Type::Aggregate(error_tag) = error.as_ref() else {
            return Err(self.failure(
                &frame.scope_module,
                frame.proc_head.source_name.span,
                "compile-time error union requires a resolved error declaration",
            ));
        };
        let Some(error_key) = error_tag.resolved_key() else {
            self.diagnostics.push(
                Diagnostic::compile_error(
                    "could not resolve the compile-time error type",
                    Some(frame.call_span),
                )
                .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        let is_error = matches!(&value, ComptimeValue::Variant { tag, .. }
            if tag.resolved_key().as_ref() == Some(&error_key));
        let value = if is_error {
            value
        } else {
            self.contextualize_comptime_value(value, payload, frame, effects)?
        };
        Ok(ComptimeValue::ErrorUnion {
            ty: expected.clone(),
            is_error,
            value: Box::new(value),
        })
    }

    fn contextualize_struct(
        &mut self,
        fields: Vec<(String, ComptimeValue)>,
        aggregate: &AggregateType,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let head = self.aggregate_definition(aggregate, frame)?;
        if head.kind != AggregateKind::Struct {
            return Err(self.failure(
                &frame.scope_module,
                frame.proc_head.source_name.span,
                format!("`{}` is not a compile-time struct value type", head.name),
            ));
        }
        let mut type_frame = aggregate_type_frame(&head, frame);
        let values = fields
            .into_iter()
            .map(|(name, value)| {
                let field = head
                    .fields
                    .iter()
                    .find(|field| field.name == name)
                    .ok_or_else(|| {
                        self.failure(
                            &frame.scope_module,
                            frame.proc_head.source_name.span,
                            format!("unknown compile-time field `{name}`"),
                        )
                    })?;
                let ty = self.field_type_in_frame(field, &mut type_frame, frame, effects)?;
                Ok((
                    name,
                    self.contextualize_comptime_value(value, &ty, frame, effects)?,
                ))
            })
            .collect::<VmResult<Vec<_>>>()?;
        Ok(ComptimeValue::StructValue(values))
    }

    pub(super) fn contextualize_variant(
        &mut self,
        tag: AggregateType,
        name: String,
        payload: Option<Box<ComptimeValue>>,
        frame: &mut ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<ComptimeValue> {
        let payload = match payload {
            None => None,
            Some(value) => {
                let head = self.aggregate_definition(&tag, frame)?;
                let field = head
                    .fields
                    .iter()
                    .find(|field| field.name == name)
                    .ok_or_else(|| {
                        self.failure(
                            &frame.scope_module,
                            frame.proc_head.source_name.span,
                            format!("unknown compile-time tag variant `{name}`"),
                        )
                    })?;
                let syntax = type_syntax_from_semantic_type(&field.ty, field.definition_span)
                    .ok_or_else(|| {
                        self.failure(
                            &frame.scope_module,
                            field.definition_span,
                            format!(
                                "unsupported compile-time tag payload type `{}`",
                                field.ty.display()
                            ),
                        )
                    })?;
                let ir = lower_comptime_type(&syntax).ok_or_else(|| {
                    self.failure(
                        &frame.scope_module,
                        field.definition_span,
                        "unsupported compile-time tag payload syntax",
                    )
                })?;
                let ty = self.lower_type_in_frame(
                    &ir,
                    &mut aggregate_type_frame(&head, frame),
                    effects,
                )?;
                Some(Box::new(
                    self.contextualize_comptime_value(*value, &ty, frame, effects)?,
                ))
            }
        };
        Ok(ComptimeValue::Variant { tag, name, payload })
    }

    /// Resolves a declared field's type in the scope of its aggregate.
    pub(super) fn field_type_in_frame(
        &mut self,
        field: &FieldDecl,
        type_frame: &mut ComptimeFrame,
        frame: &ComptimeFrame,
        effects: &mut Vec<VmEffect>,
    ) -> VmResult<Type> {
        let syntax =
            type_syntax_from_semantic_type(&field.ty, field.definition_span).ok_or_else(|| {
                self.failure(
                    &frame.scope_module,
                    field.definition_span,
                    format!(
                        "unsupported compile-time field type `{}`",
                        field.ty.display()
                    ),
                )
            })?;
        let ir = lower_comptime_type(&syntax).ok_or_else(|| {
            self.failure(
                &frame.scope_module,
                field.definition_span,
                "unsupported compile-time field type syntax",
            )
        })?;
        self.lower_type_in_frame(&ir, type_frame, effects)
    }

    pub(super) fn aggregate_definition(
        &mut self,
        aggregate: &AggregateType,
        frame: &ComptimeFrame,
    ) -> VmResult<std::sync::Arc<StructDecl>> {
        let head = aggregate
            .module_key
            .as_ref()
            .and_then(|key| self.module_envs.get(key))
            .into_iter()
            .flat_map(|env| &env.declared.source_heads)
            .find_map(|decl| match decl {
                DeclHead::Struct(head) if same_aggregate(head, aggregate) => {
                    Some(std::sync::Arc::clone(head))
                }
                _ => None,
            })
            .or_else(|| self.seen_instantiations.struct_definition(aggregate));
        let Some(head) = head else {
            self.diagnostics.push(
                Diagnostic::compile_error(
                    format!(
                        "compile-time aggregate definition `{}` is unavailable",
                        aggregate.name
                    ),
                    Some(frame.call_span),
                )
                .with_source_path(frame.scope_module.display()),
            );
            return Err(VmExit::Abort);
        };
        Ok(head)
    }
}

pub(super) fn aggregate_type_frame(head: &StructDecl, frame: &ComptimeFrame) -> ComptimeFrame {
    ComptimeFrame {
        proc_head: frame.proc_head.clone(),
        scope_module: head.generated_identity.as_ref().map_or_else(
            || head.canonical_path.module.clone(),
            |identity| identity.module.clone(),
        ),
        scope_container_id: head.container_id,
        locals: std::collections::HashMap::new(),
        local_type_syntaxes: std::collections::HashMap::new(),
        arg_displays: Vec::new(),
        arg_keys: Vec::new(),
        call_span: frame.call_span,
        give_type: None,
        loop_path: Vec::new(),
    }
}
