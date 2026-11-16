//! Deterministic optimizer scaling workloads; run with `cargo bench -p ysa-midend`.

use std::{hint::black_box, time::Instant};

use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlock, BasicBlockId, Constant, Local, LocalId, MirFunction, MirModule, MirStructTable,
    Operand, Place, PlaceProjections, Rvalue, SourceInfo, Statement, Terminator,
};
use ysa_sema::{CanonicalPath, ModuleKey, Type};

fn chain(size: u32, live: bool) -> MirModule {
    let source = SourceInfo {
        span: Span::new(0, 1),
    };
    let copy = |index| {
        Operand::Copy(Place {
            local: LocalId(index),
            projections: PlaceProjections::new(),
        })
    };
    MirModule {
        source_path: Some("benchmark.ysa".into()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        global_asm: Vec::new(),
        functions: vec![MirFunction {
            name: "chain".into(),
            canonical_path: CanonicalPath::new(ModuleKey::SourcePath("benchmark.ysa".into()))
                .child("chain"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: (0..size)
                .map(|index| Local {
                    name: index.to_string(),
                    definition_span: Some(source.span),
                    ty: Type::I32,
                    mutable: false,
                })
                .collect(),
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: (0..size)
                    .map(|index| Statement::Assign {
                        source,
                        target: Place {
                            local: LocalId(index),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source,
                            ty: Type::I32,
                            operand: if index == 0 {
                                Operand::Const(Constant::Int(1))
                            } else {
                                copy(index - 1)
                            },
                        },
                    })
                    .collect(),
                terminator: Terminator::Return {
                    source: Some(source),
                    value: Some(if live {
                        copy(size - 1)
                    } else {
                        Operand::Const(Constant::Int(0))
                    }),
                },
            }],
            return_type: Type::I32,
        }],
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for live in [false, true] {
        for size in [100, 1_000, 5_000] {
            let input = chain(size, live);
            let mut samples = Vec::with_capacity(9);
            for _ in 0..9 {
                // Construct and clone outside the timed region; include validation and destruction.
                let module = input.clone();
                let start = Instant::now();
                drop(black_box(ysa_midend::optimize(black_box(module))?));
                samples.push(start.elapsed());
            }
            samples.sort_unstable();
            println!(
                "{}_{size}: median {} us",
                if live { "live_chain" } else { "dead_chain" },
                samples[4].as_micros()
            );
        }
    }
    for size in [100, 1_000, 5_000] {
        let input = chain(size, true);
        let mut samples = Vec::with_capacity(9);
        for _ in 0..9 {
            let start = Instant::now();
            drop(black_box(ysa_mir::FunctionLiveness::analyze(black_box(
                &input.functions[0],
            ))));
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        println!("liveness_{size}: median {} us", samples[4].as_micros());
    }
    Ok(())
}
