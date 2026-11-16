//! End-to-end specialization workloads, including nominal and nested arguments.

use std::{error::Error, fmt::Write, hint::black_box, time::Instant};
use ysa_db::Database;
use ysa_driver::alloc_metrics::{CountingAllocator, allocation_metrics};

#[global_allocator]
static ALLOCATOR: CountingAllocator<std::alloc::System> =
    CountingAllocator::new(std::alloc::System);

fn source(count: usize, depth: usize) -> Result<String, std::fmt::Error> {
    let mut source =
        String::from("measure :: proc(T: type) u64 { return @intCast(u64, @sizeOf(T)) }\n");
    source.push_str("Wrap :: comptime proc(T: type) type { return struct { value: T } }\n");
    for index in 0..count {
        writeln!(source, "Item{index} :: struct {{ value: i32 }}")?;
    }
    source.push_str("main :: proc() u64 {\n");
    for index in 0..count {
        let mut ty = format!("Item{index}");
        for _ in 0..depth {
            ty = format!("Wrap({ty})");
        }
        writeln!(source, "value{index} :: measure({ty})()")?;
    }
    source.push_str("return value0\n}\n");
    Ok(source)
}

fn main() -> Result<(), Box<dyn Error>> {
    for count in [32, 128] {
        for depth in [0, 4] {
            let text = source(count, depth)?;
            let mut samples = Vec::with_capacity(9);
            for _ in 0..9 {
                let (database, id) = Database::from_source("generic-benchmark.ysa", text.clone())?;
                let before = allocation_metrics();
                let start = Instant::now();
                let result = black_box(database.mir(id));
                if !result.diagnostics.is_empty() || result.value.is_none() {
                    return Err(
                        format!("benchmark failed: {:?}", result.diagnostics.first()).into(),
                    );
                }
                let elapsed = start.elapsed().as_nanos();
                let allocation = allocation_metrics().delta_since(before);
                samples.push((
                    elapsed,
                    allocation.allocation_count,
                    allocation.allocated_bytes,
                ));
            }
            samples.sort_unstable();
            let (ns, allocations, bytes) = samples[4];
            println!(
                "generics_{count}_depth_{depth}: ns={ns} allocations={allocations} bytes={bytes}"
            );
        }
    }
    Ok(())
}
