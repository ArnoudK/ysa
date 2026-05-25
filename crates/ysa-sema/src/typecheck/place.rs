use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssignFailure {
    NonReassignableRoot,
    NonMutableRoot,
    ReadonlyView,
}

impl Analyzer {
    pub(super) fn analyze_place(
        &mut self,
        place: &syntax::PlaceSyntax,
        struct_table: &StructTable,
        decl_table: &DeclTable,
        heads: &[&DeclHead],
        module_registry: &ModuleRegistry,
        current_container_id: ContainerId,
        current_proc_decl_id: DeclId,
        env: &ScopeStack,
    ) -> Place {
        let Some(binding) = env.get(&place.root) else {
            self.diagnostics.push(Diagnostic::error(
                format!("unknown binding `{}`", place.root),
                Some(place.root_span),
            ));
            return Place {
                root: place.root.clone(),
                projections: place
                    .projections
                    .iter()
                    .map(|projection| match projection {
                        syntax::PlaceProjectionSyntax::Deref(_) => PlaceProjection::Deref,
                        syntax::PlaceProjectionSyntax::Field(field, _) => {
                            PlaceProjection::Field(field.clone())
                        }
                        syntax::PlaceProjectionSyntax::Index(index, _) => {
                            PlaceProjection::Index(self.analyze_expr(
                                index,
                                struct_table,
                                decl_table,
                                heads,
                                module_registry,
                                current_container_id,
                                current_proc_decl_id,
                                env,
                            ))
                        }
                    })
                    .collect(),
                ty: Type::Unknown,
            };
        };

        let mut current = binding.ty.clone();
        let mut can_assign = if place.projections.is_empty() {
            binding.reassignable || binding.mutable
        } else {
            binding.mutable
        };
        let mut assign_failure = if can_assign {
            None
        } else if place.projections.is_empty() {
            Some(AssignFailure::NonReassignableRoot)
        } else {
            Some(AssignFailure::NonMutableRoot)
        };
        let mut analyzed_projections = Vec::with_capacity(place.projections.len());
        for projection in &place.projections {
            match projection {
                syntax::PlaceProjectionSyntax::Deref(span) => {
                    match current.clone() {
                        Type::Pointer {
                            pointee, mutable, ..
                        } => {
                            current = pointee.as_ref().clone();
                            can_assign = mutable;
                            assign_failure = (!mutable).then_some(AssignFailure::ReadonlyView);
                        }
                        Type::Option(inner) => {
                            let message = if matches!(inner.as_ref(), Type::Pointer { .. }) {
                                "cannot dereference nullable pointer; handle `?T` with `match` first"
                            } else {
                                "cannot dereference nullable value; handle `?T` with `match` first"
                            };
                            self.diagnostics
                                .push(Diagnostic::error(message, Some(*span)));
                            current = Type::Unknown;
                        }
                        Type::Unknown => current = Type::Unknown,
                        other => {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "cannot dereference non-pointer type `{}`",
                                    other.display()
                                ),
                                Some(*span),
                            ));
                            current = Type::Unknown;
                        }
                    }
                    analyzed_projections.push(PlaceProjection::Deref);
                }
                syntax::PlaceProjectionSyntax::Field(field, _) => {
                    can_assign =
                        can_assign && lookup_field_decl(&current, field, struct_table).is_some();
                    if !can_assign && assign_failure.is_none() {
                        assign_failure = Some(AssignFailure::NonMutableRoot);
                    }
                    current =
                        lookup_field_type(&current, field, struct_table, &mut self.diagnostics);
                    analyzed_projections.push(PlaceProjection::Field(field.clone()));
                }
                syntax::PlaceProjectionSyntax::Index(index, _) => {
                    let index = self.analyze_expr(
                        index,
                        struct_table,
                        decl_table,
                        heads,
                        module_registry,
                        current_container_id,
                        current_proc_decl_id,
                        env,
                    );
                    if !gc_length_argument_valid(&index) {
                        self.diagnostics.push(Diagnostic::error(
                            format!(
                                "slice index must be an integer, found `{}`",
                                index.ty.display()
                            ),
                            Some(index.span),
                        ));
                        current = Type::Unknown;
                    } else {
                        current = match current.clone() {
                            Type::Slice {
                                element, mutable, ..
                            }
                            | Type::UnknownArray {
                                element, mutable, ..
                            } => {
                                can_assign = mutable;
                                assign_failure = (!mutable).then_some(AssignFailure::ReadonlyView);
                                element.as_ref().clone()
                            }
                            Type::FixedArray { element, .. } => element.as_ref().clone(),
                            Type::Unknown => Type::Unknown,
                            other => {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "cannot index type `{}` in assignment target",
                                        other.display()
                                    ),
                                    Some(index.span),
                                ));
                                Type::Unknown
                            }
                        };
                    }
                    analyzed_projections.push(PlaceProjection::Index(index));
                }
            }
        }

        if !can_assign {
            let span = assignment_target_span(place);
            let message = match assign_failure {
                Some(AssignFailure::NonReassignableRoot) => format!(
                    "cannot reassign `{}` because the binding is non-reassignable; declare it with `:=` or `: Type =` when reassignment is intended",
                    place.root
                ),
                Some(AssignFailure::NonMutableRoot) => format!(
                    "cannot mutate through `{}` because the binding is nonmut; use `{} : mut Type = value` when field or index mutation is intended",
                    place.root, place.root
                ),
                Some(AssignFailure::ReadonlyView) => format!(
                    "cannot assign through `{}` because the referenced view is read-only; use a `mut` pointer, slice, or unknown-length array view",
                    place.root
                ),
                None => format!(
                    "cannot assign through `{}`; declare the root as mutable or use a mutable pointer, slice, or unknown-length array view",
                    place.root
                ),
            };
            self.diagnostics
                .push(Diagnostic::error(message, Some(span)));
        }

        Place {
            root: place.root.clone(),
            projections: analyzed_projections,
            ty: current,
        }
    }
}

fn assignment_target_span(place: &syntax::PlaceSyntax) -> Span {
    place
        .projections
        .last()
        .map(|projection| match projection {
            syntax::PlaceProjectionSyntax::Deref(span)
            | syntax::PlaceProjectionSyntax::Field(_, span)
            | syntax::PlaceProjectionSyntax::Index(_, span) => {
                Span::new(place.root_span.start, span.end)
            }
        })
        .unwrap_or(place.root_span)
}
