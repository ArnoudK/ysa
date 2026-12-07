use ysa_mir::{MirModule, lower_to_mir};
use ysa_sema::{CanonicalPath, ModuleKey, analyze};
use ysa_syntax::parse;

use super::{CodegenOptions, EntryOptions, KernelRuntime, emit_llvm_ir};

fn module(source: &str) -> MirModule {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    match lower_to_mir(&analysis.module) {
        Ok(mir) => mir,
        Err(error) => panic!("test MIR must lower: {error:?}"),
    }
}

fn emit(mir: &MirModule, options: &CodegenOptions) -> String {
    match emit_llvm_ir(mir, options) {
        Ok(ir) => ir,
        Err(error) => panic!("test IR must lower: {error:?}"),
    }
}

#[test]
fn non_gc_release_pipeline_optimizes_and_rotates_modulo_the_width() {
    let mir = module(
        "left :: proc(value: u8, count: u8) u8 { return value bRotL count }
\
         right :: proc(value: u8, count: u8) u8 { return value bRotR count }
\
         main :: proc() i32 {
\
            a : u8 = left(129, 0)
\
            b : u8 = right(129, 8)
\
            c : u8 = left(129, 16)
\
            return @intCast(i32, a) + @intCast(i32, b) + @intCast(i32, c)
\
         }",
    );
    assert!(!mir.uses_gc());
    let ir = emit(
        &mir,
        &CodegenOptions {
            optimize: true,
            ..CodegenOptions::default()
        },
    );
    assert!(ir.contains("@llvm.fshl.i8"), "{ir}");
    assert!(ir.contains("@llvm.fshr.i8"), "{ir}");
    assert!(ir.contains("ret i32 387"), "{ir}");
    assert!(!ir.contains("ret i32 poison"), "{ir}");
}

#[test]
fn native_abi_temporary_storage_stays_in_the_entry_block() {
    let mir = module(
        r#"
        Triple :: struct { a: u32, b: u32, c: u32 }
        Large :: struct { a: u64, b: u64, c: u64 }
        consume :: @extern(.c, "consume", proc(value: Triple) u32)
        produce :: @extern(.c, "produce", proc() Large)
        main :: proc() i32 {
            index : mut u32 = 0
            total : mut u32 = 0
            while index < 4 {
                value : Triple = Triple.{a: index, b: 2, c: 3}
                total = total + consume(value)
                large : Large = produce()
                total = total + @intCast(u32, large.a)
                index = index + 1
            }
            return @intCast(i32, total)
        }
    "#,
    );
    let ir = emit(&mir, &CodegenOptions::default());
    let mut block = "";
    let mut allocation_count = 0;
    for line in ir.lines() {
        if let Some((label, _)) = line.split_once(':')
            && !line.starts_with(' ')
        {
            block = label;
        }
        if line.contains(" alloca ") {
            allocation_count += 1;
            assert_eq!(block, "bb0", "ABI allocation outside entry: {line}\n{ir}");
        }
    }
    assert!(
        allocation_count > 0,
        "aggregate ABI requires entry storage: {ir}"
    );
    assert!(ir.contains("@consume(i64"), "{ir}");
    assert!(ir.contains("sret("), "{ir}");
}

#[test]
fn by_value_native_c_unions_are_rejected_before_codegen() {
    for parameter in ["Choice", "Container"] {
        let mir = module(&format!(
            r#"
            Choice :: union {{ first: f64, second: f64 }}
            Container :: struct {{ choice: Choice }}
            native :: @extern(.c, "native", proc(value: {parameter}, next: f64) i32)
            invoke :: proc(value: {parameter}) i32 {{ return native(value, 1.0) }}
            main :: proc() i32 {{ return 0 }}
        "#
        ));
        let result = emit_llvm_ir(&mir, &CodegenOptions::default());
        assert!(
            matches!(result, Err(ref failure) if format!("{:?}", failure.error).contains("union `Choice`")),
            "{result:?}"
        );
    }
}

#[test]
fn entry_wrapper_uses_the_root_canonical_main() {
    let mut mir = module("main :: proc() i32 { return 7 }");
    mir.source_path = Some("root.ysa".into());
    mir.functions[0].canonical_path =
        CanonicalPath::new(ModuleKey::SourcePath("root.ysa".into())).child("main");
    let mut imported = mir.functions[0].clone();
    imported.canonical_path =
        CanonicalPath::new(ModuleKey::SourcePath("dependency.ysa".into())).child("main");
    mir.functions.insert(0, imported);
    let ir = emit(
        &mir,
        &CodegenOptions {
            entry: EntryOptions {
                wrapper: true,
                kernel_start: false,
                kernel_runtime: KernelRuntime::Disabled,
            },
            ..CodegenOptions::default()
        },
    );
    let wrapper = ir
        .split("define i32 @ysa_main_entry")
        .nth(1)
        .unwrap_or_else(|| panic!("entry wrapper must exist: {ir}"));
    let wrapper = wrapper
        .split("\n}")
        .next()
        .unwrap_or_else(|| panic!("wrapper body must exist"));
    assert!(wrapper.contains("root.ysa::main"), "{wrapper}");
    assert!(!wrapper.contains("dependency.ysa::main"), "{wrapper}");
}

#[test]
fn kernel_memory_implementations_disable_builtin_recursion() {
    let mut mir = module("main :: proc() i32 { return 0 }");
    mir.source_path = Some("root.ysa".into());
    mir.functions[0].canonical_path =
        CanonicalPath::new(ModuleKey::SourcePath("root.ysa".into())).child("main");
    let ir = emit(
        &mir,
        &CodegenOptions {
            optimize: true,
            entry: EntryOptions {
                wrapper: true,
                kernel_start: true,
                kernel_runtime: KernelRuntime::Defined,
            },
            ..CodegenOptions::default()
        },
    );
    assert!(ir.contains("\"no-builtins\""), "{ir}");
    for symbol in [
        "memset",
        "memcpy",
        "memmove",
        "memcmp",
        "strlen",
        "ysa_kernel_strlen",
    ] {
        let body = ir
            .split(&format!("@{symbol}("))
            .nth(1)
            .unwrap_or_else(|| panic!("kernel memory symbol {symbol} must exist: {ir}"));
        let body = body
            .split('}')
            .next()
            .unwrap_or_else(|| panic!("function body must exist"));
        assert!(
            !body.contains(&format!("@{symbol}(")),
            "recursive kernel builtin {symbol}: {body}"
        );
    }
}

#[test]
fn projected_gc_pointers_use_acquire_loads() {
    let mir = module(
        r"
        read :: proc(slot: ^ ^i32, values: []i32, index: u64) i32 {
            @withGC()
            return slot^^ + values[index]
        }
    ",
    );
    let ir = emit(&mir, &CodegenOptions::default());
    let read = ir
        .split("::read")
        .nth(1)
        .unwrap_or_else(|| panic!("read procedure must exist: {ir}"));
    assert!(read.contains("load atomic ptr"), "{ir}");
    assert!(read.contains(" acquire"), "{ir}");
    assert!(!read.contains("deref_ptr = load ptr"), "{ir}");
    assert!(!read.contains("slice_value = load {"), "{ir}");
}
