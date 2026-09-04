//! MIR-runtime boundary for native thread creation.

use ysa_mir::Rvalue;

use crate::{RuntimeError, RuntimeValue};

pub(super) fn eval_gc_spawn(
    source_path: Option<&str>,
    value: &Rvalue,
) -> Result<RuntimeValue, RuntimeError> {
    Err(RuntimeError::message(
        "gc.spawn requires native execution",
        source_path.map(str::to_owned),
        Some(value.source().span),
    ))
}

pub(super) fn eval_gc_join(
    source_path: Option<&str>,
    value: &Rvalue,
) -> Result<RuntimeValue, RuntimeError> {
    Err(RuntimeError::message(
        "gc.join requires native execution",
        source_path.map(str::to_owned),
        Some(value.source().span),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ysa_mir::lower_to_mir;
    use ysa_sema::{ModuleKey, analyze};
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
        let mut mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
        mir.source_path = Some("root.ysa".to_string());
        let main = mir
            .functions
            .iter_mut()
            .find(|function| function.name == "main")
            .unwrap_or_else(|| panic!("test MIR must contain main"));
        main.canonical_path.module = ModuleKey::SourcePath(Arc::from("imported.ysa"));
        let Err(error) = run_main(&mir) else {
            panic!("MIR runtime must reject native thread creation");
        };
        assert!(
            error.render(None).contains("requires native execution"),
            "{}",
            error.render(None)
        );
        assert_eq!(error.source_path.as_deref(), Some("imported.ysa"));
        assert!(error.span.is_some());
    }

    #[test]
    fn interpreter_reports_native_only_join_at_its_source() {
        let source = r"
            main :: proc() i32 {
                gc :: @createGC()
                handle : u64 = 1
                return gc.join(handle)
            }
        ";
        let analyzed = analyze(&parse(source).module);
        let mut mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
        mir.source_path = Some("root.ysa".to_string());
        let main = mir
            .functions
            .iter_mut()
            .find(|function| function.name == "main")
            .unwrap_or_else(|| panic!("test MIR must contain main"));
        main.canonical_path.module = ModuleKey::SourcePath(Arc::from("imported.ysa"));
        let Err(error) = run_main(&mir) else {
            panic!("MIR runtime must reject native thread joining");
        };
        assert!(
            error
                .render(None)
                .contains("gc.join requires native execution"),
            "{}",
            error.render(None)
        );
        assert_eq!(error.source_path.as_deref(), Some("imported.ysa"));
        assert!(error.span.is_some());
    }
}
