//! Repository maintenance and end-to-end test commands.

mod benchmarks;
mod e2e;
mod fuzz;
mod gc_stress;
mod platforms;
mod release;
mod release_validation;
mod support;

use std::{env, process::ExitCode};

#[global_allocator]
static GLOBAL_ALLOCATOR: ysa_driver::alloc_metrics::CountingAllocator<std::alloc::System> =
    ysa_driver::alloc_metrics::CountingAllocator::new(std::alloc::System);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("e2e") => e2e::run(args.collect()),
        Some("e2e-matrix") => e2e::run_matrix(args.collect()),
        Some("test-all-platforms") => platforms::run(args.collect()),
        Some("fuzz-front-end") => fuzz::run_front_end(args.collect()),
        Some("fuzz-mir") => fuzz::run_mir(args.collect()),
        Some("gc-stress") => gc_stress::run(args.collect()),
        Some("benchmark") => benchmarks::run(args.collect()),
        Some("release-bundle") => release::run(args.collect()),
        Some("benchmark-compile-child") => benchmarks::run_compile_child(args.collect()),
        _ => {
            print_usage();
            Ok(())
        }
    }
}

fn print_usage() {
    println!("usage:");
    println!(
        "  cargo run -p xtask -- e2e [--target <x86_64-linux|aarch64-linux|x86_64-windows>] [--runner <cmd...>] [--release] [--list] [case...]"
    );
    println!(
        "  cargo run -p xtask -- e2e-matrix [--target <x86_64-linux|aarch64-linux|x86_64-windows>] [--runner <cmd...>] [--release] [--list]"
    );
    println!("  cargo run -p xtask -- test-all-platforms");
    println!("  cargo run -p xtask -- fuzz-front-end [--iterations <count>] [--seed <u64>]");
    println!("  cargo run -p xtask -- fuzz-mir [--iterations <count>] [--seed <u64>]");
    println!("  cargo run -p xtask -- benchmark [--quick] [--no-check]");
    println!(
        "  cargo run -p xtask -- gc-stress [--iterations <count>] [--target <x86_64-linux|aarch64-linux|x86_64-windows>] [--runner <cmd...>]"
    );
    println!(
        "  cargo run -p xtask -- release-bundle --target <x86_64-linux|aarch64-linux> [--output <directory>]"
    );
    println!();
    println!("notes:");
    println!(
        "  - `e2e` and `e2e-matrix` run the full discovered corpus unless cases are selected explicitly"
    );
    println!("  - aarch64 runs use the runtime discovered from the installed cross toolchain");
    println!("  - `--runner` overrides the default native, QEMU, or Wine runner");
}
