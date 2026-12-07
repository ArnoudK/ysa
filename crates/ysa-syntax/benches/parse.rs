//! Parser throughput on deterministic operator-heavy source.

use std::{fmt::Write, hint::black_box, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for size in [100, 1_000, 5_000] {
        let mut source = String::new();
        for index in 0..size {
            writeln!(
                source,
                "function_{index} :: proc(a: i32, b: i32) bool {{ return a +% b <= b *| 2 }}"
            )?;
        }
        let mut samples = Vec::with_capacity(9);
        for _ in 0..9 {
            let start = Instant::now();
            let parsed = black_box(ysa_syntax::parse(black_box(&source)));
            assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
            drop(parsed);
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        println!("parse_{size}: median {} us", samples[4].as_micros());
    }
    for depth in [8, 16, 30] {
        let source = format!(
            "main :: proc() {{ return {}0{} }}",
            "f(".repeat(depth),
            ")".repeat(depth)
        );
        let start = Instant::now();
        let parsed = black_box(ysa_syntax::parse(black_box(&source)));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        println!("nested_calls_{depth}: {} us", start.elapsed().as_micros());
    }
    Ok(())
}
