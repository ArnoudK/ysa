use super::{
    Analyzer, Diagnostic, ExprAnalysisCtx, Place, PlaceProjection, PlaceProjections, ScopeStack,
    Span, Type, integer_argument_valid, lookup_field_decl, lookup_field_type, syntax,
};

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
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Place {
        let Some(binding) = env.get(&place.root) else {
            return self.analyze_unknown_place(place, ctx, env);
        };

        let mut current = binding.ty.clone();
        let (mut can_assign, mut assign_failure) = initial_assignability(
            binding.reassignable,
            binding.mutable,
            place.projections.is_empty(),
        );
        let mut analyzed_projections = PlaceProjections::new();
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
                            self.diagnostics.push(Diagnostic::nullable_dereference(
                                matches!(inner.as_ref(), Type::Pointer { .. }),
                                Some(*span),
                            ));
                            current = Type::Unknown;
                        }
                        Type::Unknown => current = Type::Unknown,
                        other => {
                            self.diagnostics.push(Diagnostic::non_pointer_dereference(
                                other.display(),
                                Some(*span),
                            ));
                            current = Type::Unknown;
                        }
                    }
                    analyzed_projections.push(PlaceProjection::Deref);
                }
                syntax::PlaceProjectionSyntax::Field(field, span) => {
                    can_assign = can_assign
                        && lookup_field_decl(&current, field, ctx.struct_table).is_some();
                    if !can_assign && assign_failure.is_none() {
                        assign_failure = Some(AssignFailure::NonMutableRoot);
                    }
                    current = lookup_field_type(
                        &current,
                        field,
                        *span,
                        ctx.struct_table,
                        &mut self.diagnostics,
                    );
                    analyzed_projections.push(PlaceProjection::Field(field.clone()));
                }
                syntax::PlaceProjectionSyntax::Index(index, _) => {
                    let index = self.analyze_expr(index, ctx, env);
                    if integer_argument_valid(&index) {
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
                                self.diagnostics.push(Diagnostic::non_indexable_type(
                                    other.display(),
                                    true,
                                    Some(index.span),
                                ));
                                Type::Unknown
                            }
                        };
                    } else {
                        self.diagnostics.push(Diagnostic::invalid_index_type(
                            index.ty.display(),
                            Some(index.span),
                        ));
                        current = Type::Unknown;
                    }
                    analyzed_projections.push(PlaceProjection::Index(Box::new(index)));
                }
            }
        }

        if !can_assign && current != Type::Unknown {
            report_assignment_failure(&mut self.diagnostics, place, assign_failure);
        }

        Place {
            root: place.root.clone(),
            projections: analyzed_projections,
            ty: current,
        }
    }

    fn analyze_unknown_place(
        &mut self,
        place: &syntax::PlaceSyntax,
        ctx: &ExprAnalysisCtx<'_>,
        env: &ScopeStack,
    ) -> Place {
        self.diagnostics.push(Diagnostic::unknown_binding(
            place.root.clone(),
            Some(place.root_span),
        ));
        Place {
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
                        PlaceProjection::Index(Box::new(self.analyze_expr(index, ctx, env)))
                    }
                })
                .collect(),
            ty: Type::Unknown,
        }
    }
}

fn initial_assignability(
    reassignable: bool,
    mutable: bool,
    root_only: bool,
) -> (bool, Option<AssignFailure>) {
    let can_assign = if root_only {
        reassignable || mutable
    } else {
        mutable
    };
    let failure = (!can_assign).then_some(if root_only {
        AssignFailure::NonReassignableRoot
    } else {
        AssignFailure::NonMutableRoot
    });
    (can_assign, failure)
}

fn report_assignment_failure(
    diagnostics: &mut Vec<Diagnostic>,
    place: &syntax::PlaceSyntax,
    failure: Option<AssignFailure>,
) {
    let reason = match failure {
        Some(AssignFailure::NonReassignableRoot) => {
            ysa_diagnostics::AssignmentTargetReason::NonReassignableRoot
        }
        Some(AssignFailure::NonMutableRoot) => {
            ysa_diagnostics::AssignmentTargetReason::NonMutableRoot
        }
        Some(AssignFailure::ReadonlyView) => ysa_diagnostics::AssignmentTargetReason::ReadonlyView,
        None => ysa_diagnostics::AssignmentTargetReason::ImmutablePath,
    };
    diagnostics.push(Diagnostic::invalid_assignment_target(
        place.root.clone(),
        reason,
        Some(assignment_target_span(place)),
    ));
}

fn assignment_target_span(place: &syntax::PlaceSyntax) -> Span {
    place
        .projections
        .last()
        .map_or(place.root_span, |projection| match projection {
            syntax::PlaceProjectionSyntax::Deref(span)
            | syntax::PlaceProjectionSyntax::Field(_, span)
            | syntax::PlaceProjectionSyntax::Index(_, span) => {
                Span::new(place.root_span.start, span.end)
            }
        })
}
