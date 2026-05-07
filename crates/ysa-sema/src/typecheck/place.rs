use super::*;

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
                None,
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
        let mut can_assign = binding.mutable;
        let mut analyzed_projections = Vec::with_capacity(place.projections.len());
        for projection in &place.projections {
            match projection {
                syntax::PlaceProjectionSyntax::Deref(_) => {
                    match current.clone() {
                        Type::Pointer {
                            pointee, mutable, ..
                        } => {
                            current = pointee.as_ref().clone();
                            can_assign = mutable;
                        }
                        Type::Option(inner) => {
                            let message = if matches!(inner.as_ref(), Type::Pointer { .. }) {
                                "cannot dereference nullable pointer; handle `?T` with `match` first"
                            } else {
                                "cannot dereference nullable value; handle `?T` with `match` first"
                            };
                            self.diagnostics.push(Diagnostic::error(message, None));
                            current = Type::Unknown;
                        }
                        Type::Unknown => current = Type::Unknown,
                        other => {
                            self.diagnostics.push(Diagnostic::error(
                                format!(
                                    "cannot dereference non-pointer type `{}`",
                                    other.display()
                                ),
                                None,
                            ));
                            current = Type::Unknown;
                        }
                    }
                    analyzed_projections.push(PlaceProjection::Deref);
                }
                syntax::PlaceProjectionSyntax::Field(field, _) => {
                    can_assign =
                        can_assign && lookup_field_decl(&current, field, struct_table).is_some();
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
                            } => {
                                can_assign = mutable;
                                element.as_ref().clone()
                            }
                            Type::Unknown => Type::Unknown,
                            other => {
                                self.diagnostics.push(Diagnostic::error(
                                    format!(
                                        "cannot index non-slice type `{}` in assignment target",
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
            self.diagnostics.push(Diagnostic::error(
                format!(
                    "cannot assign through `{}` because the place is not mutable",
                    place.root
                ),
                None,
            ));
        }

        Place {
            root: place.root.clone(),
            projections: analyzed_projections,
            ty: current,
        }
    }
}
