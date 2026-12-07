//! Repeated compile-time calls; parsing and declaration collection are not timed.

use std::{fmt::Write, hint::black_box, time::Instant};

use ysa_sema::{
    ComptimeModuleInput, DeclHead, ModuleKey, ModuleRoots, StdRoot, build_declared_module,
    builtin_module_registry, evaluate_comptime_proc_with_modules,
};
use ysa_syntax::ItemSyntax;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let roots = ModuleRoots::new(StdRoot::locate());
    for statements in [1, 32, 128] {
        for calls in [0, 1, 1_000] {
            let mut source = "step :: comptime proc(seed: i64) i64 {\n".to_owned();
            for index in 0..statements {
                writeln!(source, "value_{index} :: seed + {index}")?;
            }
            writeln!(
                source,
                "return seed\n}}\nCheck :: comptime proc() i64 {{\n\
                 total : i64 = 0\nfor 0..<{calls} |index| {{ total = total + step(index) }}\n\
                 return total\n}}"
            )?;
            let parsed = ysa_syntax::parse(&source);
            assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
            let declared = build_declared_module(
                &parsed.module,
                builtin_module_registry().next_module_id(),
                ModuleKey::SourcePath("comptime-benchmark.ysa".into()),
            );
            let syntax = parsed.module.items.iter().find_map(|item| match item {
                ItemSyntax::Proc(proc) if proc.name == "Check" => Some(proc),
                _ => None,
            });
            let head = declared.source_heads.iter().find_map(|head| match head {
                DeclHead::Proc(proc) if proc.name == "Check" => Some(proc.as_ref()),
                _ => None,
            });
            let (Some(syntax), Some(head)) = (syntax, head) else {
                return Err("benchmark entry procedure missing".into());
            };
            let mut samples = Vec::with_capacity(9);
            for _ in 0..9 {
                let start = Instant::now();
                let evaluated = black_box(evaluate_comptime_proc_with_modules(
                    ComptimeModuleInput {
                        module: black_box(&parsed.module),
                        declared: black_box(&declared),
                    },
                    &[],
                    &roots,
                    syntax,
                    head,
                    vec![],
                ));
                assert!(
                    evaluated.diagnostics.is_empty(),
                    "{:?}",
                    evaluated.diagnostics
                );
                assert_eq!(
                    evaluated
                        .value
                        .as_ref()
                        .and_then(ysa_sema::ComptimeValue::as_integer),
                    Some(calls * (calls - 1) / 2)
                );
                drop(evaluated);
                samples.push(start.elapsed());
            }
            samples.sort_unstable();
            println!(
                "comptime_{statements}_statements_{calls}_calls: median {} us",
                samples[4].as_micros()
            );
        }
    }
    Ok(())
}
