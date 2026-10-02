//! Reject observable effects while evaluating runtime assertion conditions.

use std::sync::Arc;

use ysa_diagnostics::{Diagnostic, Span};
use ysa_midend::effects::{RuntimeEffect, RuntimeEffects};
use ysa_mir::{Rvalue, Statement};

use crate::{
    Db, SourceProgram, dedup_diagnostics, effects::runtime_effects_query, mir_query,
    program_graph_query,
};

#[salsa::tracked]
pub(crate) fn diagnostics_query(db: &dyn Db, source: SourceProgram) -> Arc<Vec<Diagnostic>> {
    let pipeline = mir_query(db, source);
    let Some(mir) = &pipeline.mir else {
        return Arc::new(Vec::new());
    };
    if !mir.functions.iter().any(|function| {
        function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Assert { .. },
                        ..
                    } | Statement::Eval {
                        value: Rvalue::Assert { .. },
                        ..
                    }
                )
            })
        })
    }) {
        return Arc::new(Vec::new());
    }
    let analysis = runtime_effects_query(db, source);
    let Some(effects) = &analysis.value else {
        return Arc::new(Vec::new());
    };
    let graph = program_graph_query(db, source);
    let mut diagnostics = Vec::new();
    for (index, function) in mir.functions.iter().enumerate() {
        let summary = &effects.functions[index];
        for block in &function.blocks {
            for statement in &block.statements {
                let value = match statement {
                    Statement::Assign { value, .. } | Statement::Eval { value, .. } => value,
                    Statement::Asm { .. } => continue,
                };
                let Rvalue::Assert { info, .. } = value else {
                    continue;
                };
                let Some((span, message)) =
                    first_condition_effect(info.condition_span, summary, effects, &mir.functions)
                else {
                    continue;
                };
                let Some(origin) = graph.procedure_sources.get(&function.canonical_path) else {
                    diagnostics.push(
                        Diagnostic::invalid_mir(
                            "assertion condition has no original source",
                            Some(span),
                        )
                        .with_source_path(source.path(db)),
                    );
                    continue;
                };
                diagnostics.push(
                    Diagnostic::invalid_builtin_use("assert", message, Some(span))
                        .with_source_path(origin.origin_path(db)),
                );
            }
        }
    }
    Arc::new(dedup_diagnostics(diagnostics))
}

fn first_condition_effect(
    condition: Span,
    summary: &ysa_midend::effects::FunctionEffects,
    effects: &RuntimeEffects,
    functions: &[ysa_mir::MirFunction],
) -> Option<(Span, String)> {
    let direct = summary
        .direct
        .iter()
        .filter(|site| within(site.span, condition) && forbidden(site.effect))
        .map(|site| {
            (
                site.span,
                format!("condition {}", effect_description(site.effect)),
            )
        });
    let calls = summary.calls.iter().filter_map(|call| {
        if !within(call.span, condition) {
            return None;
        }
        let effect = effects.functions[call.callee.0 as usize]
            .transitive
            .iter()
            .find(|effect| forbidden(*effect))?;
        let Some(trace) = effects.trace(call.callee, effect) else {
            panic!(
                "runtime effect summary has no witness for {effect:?} in {:?}",
                call.callee
            );
        };
        let destination = &functions[trace.operation.function.0 as usize].name;
        Some((
            call.span,
            format!(
                "condition calls `{}`, whose reachable code {} in `{destination}`",
                functions[call.callee.0 as usize].name,
                effect_description(effect),
            ),
        ))
    });
    direct
        .chain(calls)
        .min_by_key(|(span, _)| (span.start, span.end))
}

fn within(inner: Span, outer: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn forbidden(effect: RuntimeEffect) -> bool {
    !matches!(
        effect,
        RuntimeEffect::Assertion | RuntimeEffect::Synchronization
    )
}

fn effect_description(effect: RuntimeEffect) -> &'static str {
    match effect {
        RuntimeEffect::Allocation => "allocates dynamic storage",
        RuntimeEffect::StackAllocation => "allocates variable-size stack storage",
        RuntimeEffect::Deallocation => "releases dynamic storage",
        RuntimeEffect::Collection => "may collect garbage",
        RuntimeEffect::ReferenceWrite => "writes through a reference",
        RuntimeEffect::VolatileRead => "reads volatile state",
        RuntimeEffect::Thread => "starts or joins a thread",
        RuntimeEffect::ExternalCall => "makes a native call with unknown effects",
        RuntimeEffect::IndirectCall => "makes an unresolved procedure-pointer call",
        RuntimeEffect::DynamicDispatch => "makes an unresolved protocol call",
        RuntimeEffect::Assembly => "executes inline assembly with unknown effects",
        RuntimeEffect::Synchronization | RuntimeEffect::Assertion => {
            unreachable!("allowed assertion condition effect")
        }
    }
}
