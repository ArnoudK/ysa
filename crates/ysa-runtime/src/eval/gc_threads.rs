//! MIR-runtime boundary for native thread creation.

use ysa_mir::{MirModule, Rvalue};

use crate::{RuntimeError, RuntimeValue};

pub(super) fn eval_gc_spawn(
    module: &MirModule,
    value: &Rvalue,
) -> Result<RuntimeValue, RuntimeError> {
    Err(RuntimeError::message(
        "gc.spawn requires native execution",
        module.source_path.clone(),
        Some(value.source().span),
    ))
}

#[cfg(test)]
mod tests {
    use ysa_mir::lower_to_mir;
    use ysa_sema::analyze;
    use ysa_syntax::parse;

    use crate::run_main;

    #[test]
    fn interpreter_reports_native_only_spawn_at_its_source() {
        let source = r"
            worker :: proc(arg: ^mut u8) ^mut u8 {
                gc :: @createGC()
                return arg
            }
            main :: proc() i32 {
                gc :: @createGC()
                alloc :: @createAlloc(.c_alloc)
                arg :: alloc.create(u8)
                handle : mut u64 = 0
                return gc.spawn(worker, arg, ^handle)
            }
        ";
        let analyzed = analyze(&parse(source).module);
        let mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
        let Err(error) = run_main(&mir) else {
            panic!("MIR runtime must reject native thread creation");
        };
        assert!(
            error.render(None).contains("requires native execution"),
            "{}",
            error.render(None)
        );
        assert!(error.span.is_some());
    }
}
