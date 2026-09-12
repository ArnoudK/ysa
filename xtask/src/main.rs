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

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    #[test]
    fn compiler_module_size_budgets_prevent_monolith_regressions() {
        let root = workspace_root();
        let budgets = [
            ("crates/ysa-sema/src/comptime.rs", 1_300),
            ("crates/ysa-db/src/lib.rs", 1_200),
            ("crates/ysa-db/src/module_registry.rs", 75),
            ("crates/ysa-alloc-runtime/src/lib.rs", 1_100),
            ("crates/ysa-alloc-runtime/src/allocation.rs", 100),
            ("crates/ysa-backend-llvm/src/function_lowerer.rs", 900),
            ("crates/ysa-mir/src/lower.rs", 1_550),
            ("crates/ysa-runtime/src/eval.rs", 1_850),
            ("crates/ysa-driver/src/build.rs", 550),
            ("crates/ysa-driver/src/native_link.rs", 550),
            ("crates/ysa-driver/src/native_validation.rs", 300),
            ("crates/ysa-driver/src/toolchain.rs", 275),
            ("crates/ysa-driver/src/compile.rs", 225),
            ("std/io/context.ysa", 925),
            ("std/io/model.ysa", 125),
            ("std/io/task.ysa", 110),
            ("std/file.ysa", 800),
            ("xtask/src/main.rs", 200),
            ("xtask/src/e2e.rs", 600),
            ("xtask/src/release_validation.rs", 125),
        ];

        for (relative_path, maximum_lines) in budgets {
            let source = read_workspace_file(&root, relative_path);
            let line_count = source.lines().count();
            assert!(
                line_count <= maximum_lines,
                "architecture budget exceeded: `{relative_path}` has {line_count} lines; maximum is {maximum_lines}"
            );
        }
    }

    #[test]
    fn extracted_modules_use_explicit_imports() {
        let root = workspace_root();
        let modules = [
            "crates/ysa-sema/src/comptime/lowering.rs",
            "crates/ysa-sema/src/comptime/instantiate.rs",
            "crates/ysa-sema/src/comptime/support.rs",
            "crates/ysa-sema/src/comptime/comptime_collector.rs",
            "crates/ysa-db/src/completion_context.rs",
            "crates/ysa-db/src/ide_queries.rs",
            "crates/ysa-db/src/module_registry.rs",
            "crates/ysa-alloc-runtime/src/allocation.rs",
            "crates/ysa-alloc-runtime/src/ffi.rs",
            "crates/ysa-alloc-runtime/src/stack_maps.rs",
            "crates/ysa-backend-llvm/src/function_lowerer.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_alloc.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_values.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_rvalue.rs",
            "crates/ysa-backend-llvm/src/function_lowerer_ops.rs",
            "crates/ysa-driver/src/compile.rs",
            "crates/ysa-driver/src/native_link.rs",
            "crates/ysa-driver/src/native_validation.rs",
            "crates/ysa-driver/src/toolchain.rs",
            "std/io/context.ysa",
            "std/io/model.ysa",
            "std/io/task.ysa",
            "xtask/src/e2e.rs",
            "xtask/src/fuzz.rs",
            "xtask/src/gc_stress.rs",
            "xtask/src/platforms.rs",
            "xtask/src/release.rs",
            "xtask/src/release_validation.rs",
            "xtask/src/support.rs",
        ];

        for relative_path in modules {
            let source = read_workspace_file(&root, relative_path);
            assert!(
                !source.contains("use super::*;"),
                "extracted module `{relative_path}` must declare its parent-module dependencies explicitly"
            );
        }
    }

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap_or_else(|| panic!("xtask manifest directory must have a workspace parent"))
            .to_path_buf()
    }

    fn read_workspace_file(root: &Path, relative_path: &str) -> String {
        let path = root.join(relative_path);
        fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "failed to read architecture input `{}`: {error}",
                path.display()
            )
        })
    }
}
