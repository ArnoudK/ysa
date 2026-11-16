//! Whole-query scaling and ownership costs for compiler architecture changes.

use std::{error::Error, fmt::Write, hint::black_box, time::Instant};
use ysa_db::{Database, SourceId};
use ysa_driver::alloc_metrics::{CountingAllocator, allocation_metrics};

#[global_allocator]
static ALLOCATOR: CountingAllocator<std::alloc::System> =
    CountingAllocator::new(std::alloc::System);

type BenchResult<T> = Result<T, Box<dyn Error>>;

fn source(procedures: usize, leaf_value: u8, statements: usize) -> Result<String, std::fmt::Error> {
    let mut text = String::new();
    for index in 0..32 {
        writeln!(text, "Record{index} :: struct {{ number: i32, wide: u64 }}")?;
    }
    for index in 0..procedures {
        writeln!(text, "function{index} :: proc(value: i32) i32 {{")?;
        let mut argument = "value".to_owned();
        for statement in 1..statements {
            writeln!(text, "step{statement} :: {argument} +% 1")?;
            argument = format!("step{statement}");
        }
        if index + 1 == procedures {
            writeln!(text, "return {argument} +% {leaf_value} }}")?;
        } else {
            writeln!(text, "return function{}({argument}) +% 1 }}", index + 1)?;
        }
    }
    text.push_str("main :: proc() i32 { return function0(1) }\n");
    Ok(text)
}

fn mir(database: &Database, id: SourceId) -> BenchResult<()> {
    let result = black_box(database.mir(id));
    if !result.diagnostics.is_empty() || result.value.is_none() {
        return Err(format!("benchmark MIR failed: {:?}", result.diagnostics.first()).into());
    }
    Ok(())
}

fn measure<T>(
    name: &str,
    iterations: u64,
    mut setup: impl FnMut() -> BenchResult<T>,
    mut run: impl FnMut(&mut T) -> BenchResult<()>,
) -> BenchResult<()> {
    let mut samples = Vec::with_capacity(9);
    for _ in 0..9 {
        let mut state = setup()?;
        let before = allocation_metrics();
        let start = Instant::now();
        for _ in 0..iterations {
            run(&mut state)?;
        }
        let elapsed = start.elapsed().as_nanos() / u128::from(iterations);
        let allocations = allocation_metrics().delta_since(before);
        samples.push((
            elapsed,
            allocations.allocation_count / iterations,
            allocations.allocated_bytes / iterations,
        ));
    }
    samples.sort_unstable();
    let (ns, allocations, bytes) = samples[4];
    println!("{name}: ns_per_op={ns} allocations_per_op={allocations} bytes_per_op={bytes}");
    Ok(())
}

fn main() -> BenchResult<()> {
    for (count, statements) in [(32, 1), (128, 1), (512, 1), (128, 32)] {
        let text = source(count, 1, statements)?;
        let changed = source(count, 2, statements)?;
        let suffix = if statements == 1 {
            String::new()
        } else {
            format!("_body_{statements}")
        };
        let setup =
            || -> BenchResult<_> { Ok(Database::from_source("benchmark.ysa", text.clone())?) };
        measure(
            &format!("cold_mir_{count}{suffix}"),
            1,
            setup,
            |(db, id)| mir(db, *id),
        )?;
        let warm = || -> BenchResult<_> {
            let (db, id) = setup()?;
            mir(&db, id)?;
            Ok((db, id))
        };
        measure(
            &format!("warm_parse_{count}{suffix}"),
            100,
            warm,
            |(db, id)| {
                drop(black_box(db.parse(*id)));
                Ok(())
            },
        )?;
        measure(
            &format!("warm_mir_{count}{suffix}"),
            100,
            warm,
            |(db, id)| mir(db, *id),
        )?;
        measure(
            &format!("body_edit_{count}{suffix}"),
            1,
            warm,
            |(db, id)| {
                db.update_source(*id, changed.clone());
                mir(db, *id)
            },
        )?;
    }
    Ok(())
}
