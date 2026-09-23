//! Build-controlled source and semantic checks.

mod integers;
mod nesting;
mod source;

use crate::{
    Database, Db, SourceId, SourceProgram, effects::runtime_effects_query, mir_query,
    program_graph_query,
};
use salsa::Setter;
use std::sync::Arc;
use ysa_diagnostics::{Diagnostic, DiagnosticKind, Severity, Span};
use ysa_midend::effects::{EffectCallKind, RuntimeEffect};

/// Dependency, source, and runtime restrictions selected by `std.build.Graph.checks`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BuildChecks {
    /// Reject synchronous recursion and calls whose recursion behavior is unknown.
    pub forbid_recursion: bool,
    /// Reject direct and transitive Git packages during project resolution.
    pub no_external_dependencies: bool,
    /// Reject written `usize` and `isize` types; inferred types remain permitted.
    pub require_fixed_width_integers: bool,
    /// Maximum source columns per line; absent means unlimited.
    pub max_line_width: Option<u32>,
    /// Maximum physical lines per body, including its braces.
    pub max_function_body_length: Option<u32>,
    /// Maximum nested control-flow bodies; zero permits only straight-line code.
    pub max_nesting: Option<u32>,
}

impl Database {
    /// Sets the checks for one output root and invalidates dependent diagnostics.
    pub fn set_build_checks(&mut self, source_id: SourceId, checks: BuildChecks) {
        self.set_package_checks(source_id, checks, None);
    }

    /// Sets checks and the package identity whose source checks apply to local imports.
    pub fn set_package_checks(
        &mut self,
        source_id: SourceId,
        checks: BuildChecks,
        package: Option<String>,
    ) {
        let source = self.lookup_source(source_id);
        if source.check_package(self) != package {
            source.set_check_package(self).to(package);
        }
        if source.checks(self) != checks {
            source.set_checks(self).to(checks);
        }
    }

    /// Returns the effective checks for an output root.
    #[must_use]
    pub fn build_checks(&self, source_id: SourceId) -> BuildChecks {
        self.lookup_source(source_id).checks(self)
    }

    /// Returns located policy violations for an output root.
    pub fn check_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        let mut diagnostics = self.source_check_diagnostics(source_id);
        diagnostics.extend(
            check_diagnostics_query(self, self.lookup_source(source_id))
                .iter()
                .cloned(),
        );
        crate::dedup_diagnostics(diagnostics)
    }

    /// Returns source-limit violations without requiring semantic analysis.
    pub fn source_check_diagnostics(&self, source_id: SourceId) -> Vec<Diagnostic> {
        source::diagnostics_query(self, self.lookup_source(source_id))
            .as_ref()
            .clone()
    }
}

#[salsa::tracked]
fn check_diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    if !source.checks(db).forbid_recursion {
        return Arc::new(Vec::new());
    }
    let analysis = runtime_effects_query(db, source);
    let Some(effects) = &analysis.value else {
        return Arc::new(analysis.diagnostics.clone());
    };
    let pipeline = mir_query(db, source);
    let Some(mir) = &pipeline.mir else {
        return Arc::new(analysis.diagnostics.clone());
    };
    let graph = program_graph_query(db, source);
    let mut diagnostics = Vec::new();
    let mut report = |function: ysa_mir::FunctionId, span: Span, message: String| {
        let procedure = &mir.functions[function.0 as usize];
        let Some(origin) = graph.procedure_sources.get(&procedure.canonical_path) else {
            diagnostics.push(
                Diagnostic::invalid_mir("policy operation has no original source", Some(span))
                    .with_source_path(source.path(db)),
            );
            return;
        };
        diagnostics.push(violation(origin.origin_path(db), span, message));
    };
    for component in &effects.recursive_components {
        for function in component {
            for call in &effects.functions[function.0 as usize].calls {
                if call.kind == EffectCallKind::Call
                    && component
                        .binary_search_by_key(&call.callee.0, |id| id.0)
                        .is_ok()
                {
                    report(
                        *function,
                        call.span,
                        format!(
                            "checks.forbid_recursion: call from `{}` to `{}` participates in a recursive cycle",
                            mir.functions[function.0 as usize].name,
                            mir.functions[call.callee.0 as usize].name,
                        ),
                    );
                }
            }
        }
    }
    for summary in &effects.functions {
        for site in &summary.direct {
            let boundary = match site.effect {
                RuntimeEffect::ExternalCall => "a native call without a recursion contract",
                RuntimeEffect::IndirectCall => "an unresolved procedure-pointer call",
                RuntimeEffect::DynamicDispatch => "an unresolved protocol call",
                RuntimeEffect::Assembly => "inline assembly without a recursion contract",
                _ => continue,
            };
            report(
                site.function,
                site.span,
                format!(
                    "checks.forbid_recursion: cannot prove absence of recursion across {boundary}"
                ),
            );
        }
    }
    if effects.has_global_assembly {
        // Assembly text in MIR has no spans. Use the original directives.
        for module in &graph.modules {
            for line in &module.typed.module.global_asm {
                diagnostics.push(violation(module.source.origin_path(db), line.span, "checks.forbid_recursion: cannot prove absence of recursion across global assembly".into()));
            }
        }
    }
    Arc::new(crate::dedup_diagnostics(diagnostics))
}

fn violation(path: String, span: Span, message: String) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        kind: DiagnosticKind::BuildCheckViolation {
            message: message.clone(),
        },
        message,
        span: Some(span),
        source_path: Some(path),
    }
}
