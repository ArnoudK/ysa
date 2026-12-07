use ysa_diagnostics::Span;
use ysa_sema::Type;

use super::{
    BasicBlock, BasicBlockId, FunctionLowerer, MirFunction, MirLowerError, RuntimeProc, Terminator,
    lower_error, try_index_u32,
};

pub(super) fn finish_lowered_function(
    runtime_proc: RuntimeProc<'_>,
    source_path: Option<&str>,
    function: &str,
    function_span: Option<Span>,
    gc_enabled: bool,
    mut lowerer: FunctionLowerer<'_, '_>,
    end_block: BasicBlockId,
) -> Result<MirFunction, MirLowerError> {
    let RuntimeProc { proc, export, .. } = runtime_proc;
    if !lowerer.is_terminated(end_block) {
        if proc.return_type != Type::Unit {
            return Err(lower_error(
                source_path,
                function_span,
                Some(function),
                "non-void procedure reaches the end without returning a value",
            ));
        }
        lowerer.set_terminator(
            end_block,
            Terminator::Return {
                source: None,
                value: None,
            },
        )?;
    }

    Ok(MirFunction {
        name: proc.name.to_string(),
        canonical_path: proc.canonical_path.clone(),
        source: None,
        export: export.map(|export| crate::MirExport {
            symbol: export.symbol.clone(),
            aliases: export
                .aliases
                .iter()
                .map(|alias| alias.symbol.clone())
                .collect(),
            weak: export.weak,
            hidden: export.hidden,
            section: export.section.clone(),
            abi: crate::CallAbi::NativeC,
            span: export.span,
        }),
        gc_enabled,
        param_count: proc.params.len(),
        locals: lowerer.locals,
        blocks: lowerer
            .blocks
            .into_iter()
            .enumerate()
            .map(|(index, draft)| {
                let id = BasicBlockId(try_index_u32(
                    index,
                    "MIR basic-block arena",
                    source_path,
                    function_span,
                    Some(function),
                )?);
                let terminator = draft.terminator.ok_or_else(|| {
                    lower_error(
                        source_path,
                        function_span,
                        Some(function),
                        format!("basic block {index} has no terminator"),
                    )
                })?;
                Ok(BasicBlock {
                    id,
                    statements: draft.statements,
                    terminator,
                })
            })
            .collect::<Result<Vec<_>, MirLowerError>>()?,
        return_type: proc.return_type.clone(),
    })
}
