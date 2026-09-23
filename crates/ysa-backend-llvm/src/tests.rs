use std::sync::Arc;

use ysa_mir::{
    BasicBlock, BasicBlockId, CallAbi, CallTarget, Constant, FunctionId, Local, LocalId,
    MirAggregateKind, MirFunction, MirModule, MirStruct, MirStructTable, Operand, Place,
    PlaceProjections, Projection, Rvalue, SourceInfo, Statement, Terminator, lower_to_mir,
};
use ysa_sema::{AggregateType, BinaryOp, CanonicalPath, DeclId, ModuleKey, Type, analyze};
use ysa_syntax::parse;

use super::{
    CodegenOptions, EntryOptions, ExecutionPlan, KernelRuntime, LlvmCodeModel, LlvmRelocationModel,
    Target, emit_llvm_ir, emit_object, llvm_index,
};

fn aggregate(name: &str) -> Type {
    Type::Aggregate(AggregateType {
        decl_id: DeclId(1),
        module_key: Some(ysa_sema::ModuleKey::SourcePath(
            "test.ysa".to_string().into(),
        )),
        generated_identity: None,
        name: name.into(),
    })
}

fn function_path(path: &str) -> CanonicalPath {
    let mut segments = path.split("::");
    let module = segments
        .next()
        .unwrap_or_else(|| panic!("test function path `{path}` must include a module"));
    segments.fold(
        CanonicalPath::new(ModuleKey::SourcePath(module.into())),
        |path, segment| path.child(segment),
    )
}

#[test]
fn linux_targets_map_to_expected_llvm_triples() {
    assert_eq!(
        Target::LINUX_X86_64.llvm_triple(),
        Some("x86_64-unknown-linux-gnu")
    );
    assert_eq!(
        Target::LINUX_AARCH64.llvm_triple(),
        Some("aarch64-unknown-linux-gnu")
    );
}

#[test]
fn oversized_llvm_indices_return_structured_errors() {
    let Err(error) = llvm_index(usize::MAX, "regression index") else {
        panic!("test expected an oversized-index error");
    };
    assert_eq!(
        error,
        super::BackendError::InvalidMir(
            "regression index exceeds LLVM's u32 index space".to_string()
        )
    );
}

#[test]
fn malformed_mir_backend_failure_preserves_source_location() {
    let source = "main :: proc() i32 { value : i32 = 1 return value }";
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mut mir = lower_to_mir(&analysis.module).required();
    mir.source_path = Some("malformed.ysa".to_string());
    let Statement::Assign { source, target, .. } = &mut mir.functions[0].blocks[0].statements[0]
    else {
        panic!("malformed MIR fixture must begin with an assignment");
    };
    let expected_span = source.span;
    target.projections.push(Projection::Deref);

    let Err(failure) = emit_llvm_ir(&mir, &CodegenOptions::default()) else {
        panic!("malformed MIR must not reach LLVM lowering");
    };
    assert_eq!(failure.source_path.as_deref(), Some("malformed.ysa"));
    assert_eq!(failure.span, Some(expected_span));
    assert!(matches!(
        failure.error,
        super::BackendError::InvalidMir(ref message)
            if message.contains("deref projection requires a pointer")
    ));
    assert!(failure.llvm_ir.is_none());
}

#[test]
fn linux_targets_use_64_bit_pointers() {
    assert_eq!(Target::LINUX_X86_64.pointer_size(), Some(8));
    assert_eq!(Target::LINUX_AARCH64.pointer_size(), Some(8));
}

#[test]
fn arm64_execution_uses_qemu() {
    let plan = ExecutionPlan::for_binary(Target::LINUX_AARCH64, "demo");
    assert_eq!(plan.program, "qemu-aarch64");
    assert_eq!(plan.args, vec!["demo".to_string()]);
}

#[test]
fn host_x86_64_execution_runs_binary_directly() {
    let plan = ExecutionPlan::for_binary(Target::LINUX_X86_64, "demo");
    assert_eq!(plan.program, "demo");
    assert!(plan.args.is_empty());
}

#[test]
fn default_codegen_options_target_linux_x86_64() {
    let options = CodegenOptions::default();
    assert_eq!(options.target, Target::LINUX_X86_64);
    assert!(!options.emit_ir);
    assert!(!options.optimize);
    assert_eq!(options.llvm.cpu, "generic");
    assert!(options.llvm.features.is_empty());
    assert_eq!(options.llvm.reloc_model, LlvmRelocationModel::Default);
    assert_eq!(options.llvm.code_model, LlvmCodeModel::Default);
}

#[test]
fn emits_llvm_ir_for_direct_call_and_checked_add() {
    let module = demo_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("target triple = \"x86_64-unknown-linux-gnu\""));
    assert!(ir.contains("define i32 @\"demo.ysa::add_one\"(i32"));
    assert!(ir.contains("define i32 @\"demo.ysa::main\"()"));
    assert!(ir.contains("call { i32, i1 } @llvm.sadd.with.overflow.i32"));
    assert!(ir.contains("call i32 @\"demo.ysa::add_one\""));
}

#[test]
fn emits_module_level_assembly() {
    let mut module = demo_module();
    module.global_asm = vec![
        ".text".to_string(),
        ".weak ysa_test_assembly".to_string(),
        "ysa_test_assembly:".to_string(),
        "ret".to_string(),
    ];

    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();

    assert!(ir.contains("module asm"), "{ir}");
    assert!(ir.contains("ysa_test_assembly"), "{ir}");
}

#[test]
fn emits_native_symbol_controls() {
    let source = r#"
        @export(.c, "ysa_value", value, [
            .weak,
            .hidden,
            .section(".text.ysa_value"),
            .alias("ysa_value_alias"),
        ])
        value :: proc() i32 { return 42 }
    "#;
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();

    assert!(
        ir.contains("define weak hidden i32 @ysa_value()")
            && ir.contains("section \".text.ysa_value\""),
        "{ir}"
    );
    assert!(
        ir.contains("@ysa_value_alias = weak hidden alias i32 (), ptr @ysa_value"),
        "{ir}"
    );
}

#[test]
fn aarch64_kernel_start_locates_environment_after_argv() {
    let options = CodegenOptions {
        target: Target::LINUX_AARCH64,
        entry: EntryOptions {
            wrapper: true,
            kernel_start: true,
            kernel_runtime: KernelRuntime::Defined,
        },
        ..CodegenOptions::default()
    };

    let ir = emit_llvm_ir(&demo_module(), &options).required();

    assert!(ir.contains("add x2, x1, x0, lsl #3"), "{ir}");
    assert!(ir.contains("add x2, x2, 8"), "{ir}");
}

#[test]
fn referenced_kernel_runtime_uses_kernel_environment_symbols() {
    let source = r#"
        environment_base :: @extern(.c, "ysa_environment_base", proc() ^mut u8)
        environment_lock :: @extern(.c, "ysa_environment_lock", proc() void)
        environment_unlock :: @extern(.c, "ysa_environment_unlock", proc() void)
        environment_commit :: @extern(.c, "ysa_environment_commit", proc(replacement: ^mut u8) void)

        main :: proc() i32 {
            environment_lock()
            base :: environment_base()
            environment_commit(base)
            environment_unlock()
            return 0
        }
    "#;
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        entry: EntryOptions {
            wrapper: false,
            kernel_start: false,
            kernel_runtime: KernelRuntime::Referenced,
        },
        ..CodegenOptions::default()
    };

    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(ir.contains("@ysa_kernel_environ"), "{ir}");
    assert!(ir.contains("@ysa_kernel_free"), "{ir}");
    assert!(!ir.contains("@environ"), "{ir}");
    assert!(!ir.contains("@free"), "{ir}");
}

#[test]
fn emits_a_runtime_guard_for_dynamic_shift_counts() {
    let source = r"
            shift :: proc(value: u8, count: u8) u8 {
                return value bShl count
            }

            main :: proc() i32 {
                return @intCast(i32, shift(1, 1))
            }
        ";
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(ir.contains("icmp uge i8"), "{ir}");
    assert!(ir.contains("shift_out_of_range"), "{ir}");
}

#[test]
fn emits_gc_allocation_statepoints() {
    let source = r"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                single :: gc.allocator().create(i32)
                single^ = 7
                extra :: bump()
                return single^ + extra
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();
    let statepoint_count = ir.matches("llvm.experimental.gc.statepoint").count()
        + ir.matches("llvm.gc.statepoint").count();

    assert!(ir.contains("gc \"statepoint-example\""), "{ir}");
    assert!(ir.contains("addrspace(1)"), "{ir}");
    assert!(
        ir.contains("declare ptr @ysa_gc_alloc_raw(ptr, i64, i64, ptr, i64)"),
        "{ir}"
    );
    assert!(ir.contains("declare ptr @ysa_gc_runtime_create()"), "{ir}");
    assert!(
        ir.contains("declare void @ysa_gc_runtime_destroy(ptr)"),
        "{ir}"
    );
    assert!(
        ir.contains("declare void @ysa_gc_register_current_thread(ptr)"),
        "{ir}"
    );
    assert!(
        ir.contains("declare void @ysa_gc_unregister_current_thread(ptr)"),
        "{ir}"
    );
    assert!(
        ir.contains("call void @ysa_gc_register_current_thread(ptr %gc_runtime_create)"),
        "{ir}"
    );
    assert!(
        ir.contains("call void @ysa_gc_unregister_current_thread(ptr %gc_runtime_create)"),
        "{ir}"
    );
    assert!(
        ir.contains("gc.statepoint") || ir.contains("experimental.gc.statepoint"),
        "{ir}"
    );
    assert!(ir.contains("@\"<memory>::bump\""), "{ir}");
    assert!(statepoint_count >= 2, "{ir}");
}

#[test]
fn keeps_loop_carried_gc_slice_live_across_allocations() {
    let source = include_str!("../../../e2e/cases/gc/concurrent_stress.ysa");
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(
        &mir,
        &CodegenOptions {
            optimize: true,
            ..CodegenOptions::default()
        },
    )
    .required();
    let allocation_statepoints = ir
        .lines()
        .filter(|line| line.contains("gc.statepoint") && line.contains("@ysa_gc_alloc"))
        .collect::<Vec<_>>();

    assert!(allocation_statepoints.len() >= 2, "{ir}");
    assert!(
        allocation_statepoints
            .iter()
            .any(|line| line.contains("\"gc-live\"(ptr addrspace(1)")),
        "{ir}"
    );
    assert!(ir.contains("gc.relocate.p1"), "{ir}");
}

#[test]
fn gc_modules_keep_stack_maps_for_non_gc_call_frames() {
    let source = r"
            bump :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                single :: gc.allocator().create(i32)
                single^ = 7
                extra :: bump()
                return single^ + extra
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(
        ir.contains("define noundef i32 @\"<memory>::bump\"()"),
        "{ir}"
    );
    let bump = ir
        .lines()
        .find(|line| line.contains("define noundef i32 @\"<memory>::bump\"()"))
        .unwrap_or_else(|| panic!("missing bump definition:\n{ir}"));
    assert!(bump.contains("gc \"statepoint-example\""), "{bump}");
    assert!(
        ir.contains("call void @ysa_gc_register_current_thread(ptr %gc_runtime_create)"),
        "{ir}"
    );
    assert!(
        ir.contains("call void @ysa_gc_unregister_current_thread(ptr %gc_runtime_create)"),
        "{ir}"
    );
    assert!(!ir.contains("gc.result.i32"), "{ir}");
}

#[test]
fn gc_functions_exit_around_native_calls() {
    let source = r#"
            native_value :: @extern(.c, "native_value", proc() i32)

            main :: proc() i32 {
                @withGC()
                return native_value()
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(ir.contains("ysa_gc_exit_managed"), "{ir}");
    assert!(ir.contains("ysa_gc_enter_managed"), "{ir}");
    assert!(
        ir.matches("llvm.experimental.gc.statepoint").count() >= 2,
        "{ir}"
    );
}

#[test]
fn gc_modules_exit_managed_execution_around_inline_assembly() {
    let source = r#"
            passthrough :: proc(value: i64) i64 {
                result : mut i64 = 0
                @asm(
                    ["movq %rdi, %rax"],
                    [
                        in ("rdi") value,
                        out ("rax") result,
                    ],
                    [],
                )
                return result
            }

            main :: proc() i32 {
                @withGC()
                return @truncate(i32, passthrough(7))
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();

    assert!(ir.contains("call void @ysa_gc_exit_managed()"), "{ir}");
    assert!(ir.contains("call void @ysa_gc_enter_managed()"), "{ir}");
}

#[test]
fn unsafe_gc_externs_exclude_collection_for_the_call() {
    let source = r#"
            native_value :: @extern(.c, "native_value", proc() i32, .gc_unsafe)

            main :: proc() i32 {
                @withGC()
                return native_value()
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(ir.contains("call void @ysa_gc_begin_unsafe_ffi()"), "{ir}");
    assert!(ir.contains("call void @ysa_gc_end_unsafe_ffi()"), "{ir}");
}

#[test]
fn leaves_runtime_gc_thread_hooks_out_of_non_gc_modules() {
    let source = r"
            bump :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                return bump()
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(!ir.contains("ysa_gc_register_current_thread"), "{ir}");
    assert!(!ir.contains("ysa_gc_unregister_current_thread"), "{ir}");
    assert!(!ir.contains("gc \"statepoint-example\""), "{ir}");
}

#[test]
fn emits_llvm_ir_for_gc_collect_calls() {
    let source = r"
            main :: proc() u64 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                live :: alloc.create(i32)
                dead :: alloc.create(i32)
                live^ = 7
                dead = live
                return gc.collect()
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(ir.contains("declare i64 @ysa_gc_collect(ptr)"), "{ir}");
    assert!(ir.contains("@ysa_gc_collect"), "{ir}");
    assert!(
        ir.contains("gc.statepoint") || ir.contains("experimental.gc.statepoint"),
        "{ir}"
    );
    assert!(
        ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
        "{ir}"
    );
    assert!(
        !ir.contains("i64 2882400000, i32 0, ptr elementtype(i64 ()) @ysa_gc_collect"),
        "{ir}"
    );
}

#[test]
fn skips_write_barrier_for_stack_local_gc_pointer_assignments() {
    let source = r"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                alloc :: gc.allocator()
                first :: alloc.create(i32)
                second :: alloc.create(i32)
                first^ = 7
                second = first
                gc.collect()
                return second^
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(
        ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
        "{ir}"
    );
    assert!(!ir.contains("call void @ysa_gc_write_barrier"), "{ir}");
}

#[test]
fn optimized_gc_collect_preserves_live_slice_root_metadata() {
    let source = r"
            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                live :: gc.allocator().alloc(i32, 8)
                live[7] = 7
                _ = gc.collect()
                return live[7]
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(
        &mir,
        &CodegenOptions {
            optimize: true,
            ..CodegenOptions::default()
        },
    )
    .required();

    assert!(ir.contains("gc-live"), "{ir}");
}

#[test]
fn gc_realloc_result_remains_live_across_a_nested_safepoint() {
    let source = r"
            inner :: proc() u64 {
                @withGC()
                gc :: @createGC()
                return gc.collect()
            }

            main :: proc() i32 {
                @withGC()
                gc :: @createGC()
                values := gc.allocator().alloc(i32, 2)
                values = gc.allocator().realloc(values, 4)
                _ = inner()
                return values[0]
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    assert!(
        ir.lines()
            .any(|line| line.contains("@\"<memory>::inner\"") && line.contains("gc-live")),
        "{ir}"
    );
}

#[test]
fn lowers_gc_enabled_functions_without_gc_allocations() {
    let source = r"
            main :: proc() i32 {
                @withGC()
                return 5
            }
        ";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();
    let options = CodegenOptions {
        optimize: true,
        ..CodegenOptions::default()
    };
    let ir = emit_llvm_ir(&mir, &options).required();

    assert!(ir.contains("gc \"statepoint-example\""), "{ir}");
    assert!(ir.contains("ysa_gc_safepoint_poll"), "{ir}");
    assert!(
        !ir.contains("define ptr addrspace(1) @ysa_gc_alloc"),
        "{ir}"
    );
}

#[test]
fn emits_gc_trace_helpers_for_nested_gc_fields() {
    let node_ty = aggregate("Node");
    let node_ptr_ty = Type::Pointer {
        pointee: Arc::new(node_ty.clone()),
        mutable: true,
        gc_managed: true,
        allocator: Some(ysa_sema::AllocatorKind::Gc),
    };
    let mut structs = MirStructTable::new();
    structs.insert(
        ysa_sema::ModuleKey::SourcePath("test.ysa".to_string().into()),
        DeclId(1),
        ysa_mir::MirStruct {
            name: "Node".to_string(),
            kind: ysa_mir::MirAggregateKind::Struct,
            field_names: vec!["child".to_string()],
            field_types: vec![Type::Pointer {
                pointee: Arc::new(Type::I32),
                mutable: true,
                gc_managed: true,
                allocator: Some(ysa_sema::AllocatorKind::Gc),
            }],
        },
    );
    let module = MirModule {
        source_path: Some("test.ysa".to_string()),
        line_starts: vec![0],
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("test.ysa::main"),
            source: None,
            export: None,
            gc_enabled: true,
            param_count: 0,
            locals: vec![Local {
                name: "node".to_string(),
                definition_span: None,
                ty: node_ptr_ty.clone(),
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Assign {
                    source: SourceInfo {
                        span: ysa_diagnostics::Span::new(0, 0),
                    },
                    target: Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Alloc {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        allocator_value: Operand::Const(Constant::Allocator(
                            ysa_sema::AllocatorKind::Gc,
                        )),
                        ty: node_ptr_ty,
                        element_ty: node_ty,
                        count: Operand::Const(Constant::Int(1)),
                    },
                }],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();

    assert!(
        ir.contains("declare void @ysa_gc_mark_edge(ptr, ptr)"),
        "{ir}"
    );
    assert!(ir.contains("define void @ysa_gc_trace_"), "{ir}");
    assert!(ir.contains("call void @ysa_gc_mark_edge"), "{ir}");
    assert!(ir.contains("ptr nonnull @ysa_gc_trace_"), "{ir}");
}

#[test]
fn emits_llvm_ir_with_debug_metadata() {
    let module = demo_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DICompileUnit"));
    assert!(ir.contains("distinct !DISubprogram"));
    assert!(ir.contains("!dbg !"));
    assert!(ir.contains("!DILocation("));
    assert!(ir.contains("!DILocalVariable(name: \"value\""));
    assert!(ir.contains("!DILocalVariable(name: \"result\""));
}

#[test]
fn emits_llvm_ir_with_function_signature_debug_types() {
    let module = MirModule {
        source_path: Some("sig.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "flag".to_string(),
            canonical_path: function_path("sig.ysa::flag"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Bool(true))),
                },
            }],
            return_type: Type::Bool,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DISubprogram(name: \"flag\""));
    assert!(ir.contains("!DISubroutineType(flags: DIFlagPublic, types: !"));
    assert!(ir.contains("!DIBasicType(name: \"bool\""));
}

#[test]
fn emits_llvm_ir_with_lexical_block_for_local_scope() {
    let module = MirModule {
        source_path: Some("scope.ysa".to_string()),
        line_starts: vec![0, 8],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("scope.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "inner".to_string(),
                definition_span: Some(ysa_diagnostics::Span::new(8, 13)),
                ty: Type::I32,
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("distinct !DILexicalBlock(scope: !"));
    assert!(ir.contains("line: 2, column: 1"));
    assert!(ir.contains("!DILocalVariable(name: \"inner\", scope: !"));
}

#[test]
fn source_less_blocks_do_not_inherit_another_functions_debug_scope() {
    let source = SourceInfo {
        span: ysa_diagnostics::Span::new(8, 9),
    };
    let first = MirFunction {
        name: "first".to_string(),
        canonical_path: function_path("debug.ysa::first"),
        source: None,
        export: None,
        gc_enabled: false,
        param_count: 0,
        locals: vec![Local {
            name: "value".to_string(),
            definition_span: Some(source.span),
            ty: Type::I32,
            mutable: false,
        }],
        blocks: vec![BasicBlock {
            id: BasicBlockId(0),
            statements: vec![Statement::Assign {
                source,
                target: Place {
                    local: LocalId(0),
                    projections: PlaceProjections::new(),
                },
                value: Rvalue::Use {
                    source,
                    ty: Type::I32,
                    operand: Operand::Const(Constant::Int(1)),
                },
            }],
            terminator: Terminator::Return {
                source: Some(source),
                value: Some(Operand::Copy(Place {
                    local: LocalId(0),
                    projections: PlaceProjections::new(),
                })),
            },
        }],
        return_type: Type::I32,
    };
    let second = MirFunction {
        name: "second".to_string(),
        canonical_path: function_path("debug.ysa::second"),
        source: None,
        export: None,
        gc_enabled: false,
        param_count: 0,
        locals: vec![],
        blocks: vec![
            BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Goto {
                    target: BasicBlockId(1),
                },
            },
            BasicBlock {
                id: BasicBlockId(1),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(2))),
                },
            },
        ],
        return_type: Type::I32,
    };
    let module = MirModule {
        source_path: Some("debug.ysa".to_string()),
        line_starts: vec![0, 8],
        structs: MirStructTable::new(),
        functions: vec![first, second],
        global_asm: Vec::new(),
    };

    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DISubprogram(name: \"first\""));
    assert!(ir.contains("!DISubprogram(name: \"second\""));
}

#[test]
fn emits_llvm_ir_for_switch_control_flow() {
    let module = switch_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("switch i1"));
}

#[test]
fn emits_llvm_ir_for_string_match_control_flow() {
    let module = string_match_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("call i32 @memcmp"));
    assert!(ir.contains("str_match_check_0"));
}

#[test]
fn emits_object_for_x86_64() {
    let module = demo_module();
    let object = emit_object(&module, &CodegenOptions::default()).required();
    assert!(!object.is_empty());
}

#[test]
fn emits_object_for_aarch64() {
    let module = demo_module();
    let options = CodegenOptions {
        target: Target::LINUX_AARCH64,
        ..CodegenOptions::default()
    };
    let object = emit_object(&module, &options).required();
    assert!(!object.is_empty());
}

fn demo_module() -> MirModule {
    MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![
            MirFunction {
                name: "add_one".to_string(),
                canonical_path: function_path("demo.ysa::add_one"),
                source: None,
                export: None,
                gc_enabled: false,
                param_count: 1,
                locals: demo_add_locals(),
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(1),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Binary {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: Type::I32,
                            lhs: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: PlaceProjections::new(),
                            }),
                            op: BinaryOp::Add,
                            rhs: Operand::Const(Constant::Int(1)),
                        },
                    }],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Copy(Place {
                            local: LocalId(1),
                            projections: PlaceProjections::new(),
                        })),
                    },
                }],
                return_type: Type::I32,
            },
            MirFunction {
                name: "main".to_string(),
                canonical_path: function_path("demo.ysa::main"),
                source: None,
                export: None,
                gc_enabled: false,
                param_count: 0,
                locals: vec![Local {
                    name: "result".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Call {
                            params: std::sync::Arc::from([Type::I32]),
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: Type::I32,
                            callee: CallTarget::Function(FunctionId(0)),
                            abi: CallAbi::Ysa,
                            safepoint: false,
                            args: Box::new(vec![Operand::Const(Constant::Int(41))].into()),
                        },
                    }],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Copy(Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        })),
                    },
                }],
                return_type: Type::I32,
            },
        ],
        global_asm: Vec::new(),
    }
}

fn demo_add_locals() -> Vec<Local> {
    vec![
        Local {
            name: "value".to_string(),
            definition_span: None,
            ty: Type::I32,
            mutable: false,
        },
        Local {
            name: "result".to_string(),
            definition_span: None,
            ty: Type::I32,
            mutable: false,
        },
    ]
}

fn string_match_module() -> MirModule {
    MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("demo.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "value".to_string(),
                definition_span: None,
                ty: Type::String,
                mutable: false,
            }],
            blocks: vec![
                BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: Type::String,
                            operand: Operand::Const(Constant::String("yes".to_string())),
                        },
                    }],
                    terminator: Terminator::Switch {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        discr: Operand::Copy(Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        }),
                        arms: vec![(Constant::String("yes".to_string()), BasicBlockId(1))],
                        otherwise: Some(BasicBlockId(2)),
                    },
                },
                BasicBlock {
                    id: BasicBlockId(1),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(1))),
                    },
                },
                BasicBlock {
                    id: BasicBlockId(2),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                },
            ],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    }
}

fn switch_module() -> MirModule {
    MirModule {
        source_path: Some("switch.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("switch.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "flag".to_string(),
                definition_span: None,
                ty: Type::Bool,
                mutable: false,
            }],
            blocks: vec![
                BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: Type::Bool,
                            operand: Operand::Const(Constant::Bool(true)),
                        },
                    }],
                    terminator: Terminator::Switch {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        discr: Operand::Copy(Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        }),
                        arms: vec![(Constant::Bool(true), BasicBlockId(1))],
                        otherwise: Some(BasicBlockId(2)),
                    },
                },
                BasicBlock {
                    id: BasicBlockId(1),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(1))),
                    },
                },
                BasicBlock {
                    id: BasicBlockId(2),
                    statements: vec![],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                },
            ],
            return_type: Type::I64,
        }],
        global_asm: Vec::new(),
    }
}

#[test]
fn emits_llvm_ir_for_structs() {
    let mut structs = MirStructTable::new();
    structs.insert(
        ModuleKey::SourcePath("test.ysa".to_string().into()),
        DeclId(1),
        MirStruct {
            name: "Vec2".to_string(),
            kind: MirAggregateKind::Struct,
            field_names: vec!["x".to_string(), "y".to_string()],
            field_types: vec![Type::I32, Type::I32],
        },
    );
    let module = MirModule {
        source_path: Some("vec2.ysa".to_string()),
        line_starts: vec![0],
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("vec2.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![
                Local {
                    name: "point".to_string(),
                    definition_span: None,
                    ty: aggregate("Vec2"),
                    mutable: true,
                },
                Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                },
            ],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![
                    Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::AggregateStruct {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: aggregate("Vec2"),
                            fields: vec![
                                Operand::Const(Constant::Int(1)),
                                Operand::Const(Constant::Int(2)),
                            ],
                        },
                    },
                    Statement::Assign {
                        source: SourceInfo {
                            span: ysa_diagnostics::Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(1),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Binary {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: Type::I32,
                            lhs: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![Projection::Field(1)].into(),
                            }),
                            op: BinaryOp::Add,
                            rhs: Operand::Const(Constant::Int(1)),
                        },
                    },
                ],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Copy(Place {
                        local: LocalId(1),
                        projections: PlaceProjections::new(),
                    })),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("%Vec2 = type { i32, i32 }"));
    assert!(ir.contains("getelementptr inbounds"));
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"Vec2\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"x\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"y\""));
}

#[test]
fn emits_llvm_ir_with_tag_debug_field_metadata() {
    let mut structs = MirStructTable::new();
    structs.insert(
        ModuleKey::SourcePath("tag.ysa".to_string().into()),
        DeclId(1),
        MirStruct {
            name: "MyTag".to_string(),
            kind: MirAggregateKind::Tag,
            field_names: vec!["$tag".to_string(), "num".to_string()],
            field_types: vec![Type::U8, Type::I32],
        },
    );
    let module = MirModule {
        source_path: Some("tag.ysa".to_string()),
        line_starts: vec![0],
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("tag.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "value".to_string(),
                definition_span: None,
                ty: Type::Aggregate(AggregateType {
                    decl_id: DeclId(1),
                    module_key: Some(ysa_sema::ModuleKey::SourcePath(
                        "tag.ysa".to_string().into(),
                    )),
                    generated_identity: None,
                    name: "MyTag".into(),
                }),
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"MyTag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"num\""));
}

#[test]
fn emits_llvm_ir_with_option_debug_field_metadata() {
    let module = MirModule {
        source_path: Some("option.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("option.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "value".to_string(),
                definition_span: None,
                ty: Type::Option(Arc::new(Type::I32)),
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"?i32\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"some\""));
}

#[test]
fn emits_llvm_ir_with_error_union_debug_field_metadata() {
    let mut structs = MirStructTable::new();
    structs.insert(
        ModuleKey::SourcePath("result.ysa".to_string().into()),
        DeclId(1),
        MirStruct {
            name: "MyError".to_string(),
            kind: MirAggregateKind::Tag,
            field_names: vec!["$tag".to_string(), "not_found".to_string()],
            field_types: vec![Type::U8, Type::Unit],
        },
    );
    let module = MirModule {
        source_path: Some("result.ysa".to_string()),
        line_starts: vec![0],
        structs,
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("result.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "value".to_string(),
                definition_span: None,
                ty: Type::ErrorUnion {
                    error: Arc::new(Type::Aggregate(AggregateType {
                        decl_id: DeclId(1),
                        module_key: Some(ysa_sema::ModuleKey::SourcePath(
                            "result.ysa".to_string().into(),
                        )),
                        generated_identity: None,
                        name: "MyError".into(),
                    })),
                    payload: Arc::new(Type::I32),
                },
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"MyError!i32\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"err\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"ok\""));
}

#[test]
fn emits_llvm_ir_with_string_debug_field_metadata() {
    let module = MirModule {
        source_path: Some("string.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("string.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "value".to_string(),
                definition_span: None,
                ty: Type::String,
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"string\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"len\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"bytes\""));
}

#[test]
fn emits_llvm_ir_with_slice_debug_field_metadata() {
    let module = MirModule {
        source_path: Some("slice.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("slice.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![Local {
                name: "value".to_string(),
                definition_span: None,
                ty: Type::Slice {
                    element: Arc::new(Type::I32),
                    zero_terminated: false,
                    mutable: false,
                    gc_managed: false,
                    allocator: None,
                },
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).required();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"[]i32\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"len\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"ptr\""));
}
#[test]
fn unknown_array_pointers_support_inout_assembly() {
    let source = r#"
        main :: proc() u8 {
            byte : mut u8 = 42
            pointer : mut [*]mut u8 = @ptrCast([*]mut u8, ^byte)
            @asm(["movq $0, $0"], [inout ("rax") pointer], [])
            return pointer[0]
        }
    "#;
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    assert!(ir.contains("call i64 asm"), "{ir}");
    assert!(ir.contains("={rax},0"), "{ir}");
}

#[test]
fn inout_asm_lowering_uses_output_and_tied_input_constraints() {
    let source = concat!(
        "main :: proc() i64 {\n",
        "    v : mut i64 = 10\n",
        "    @asm([\"addq $$32, $0\"], [inout (\"rax\") v], [])\n",
        "    return v - 42\n",
        "}\n",
    );
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    let constraint_line = ir
        .lines()
        .find(|line| line.contains("call i64 asm"))
        .unwrap_or_else(|| panic!("expected an inline-asm call in:\n{ir}"));
    assert!(
        constraint_line.contains(r#""={rax},0"(i64 %"#),
        "inout requires an output constraint tied to the input value, got: {constraint_line}"
    );
}

#[test]
fn asm_template_references_renumber_from_declaration_to_llvm_order() {
    let source = concat!(
        "main :: proc() i64 {\n",
        "    a : mut i64 = 6\n",
        "    sum : mut i64 = 0\n",
        "    @asm([\"movq $1, $0\"], [in (\"rdi\") a, out (\"rax\") sum], [])\n",
        "    return sum - 6\n",
        "}\n",
    );
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    // Declaration order is `[in $0, out $1]`; LLVM constraint order puts the
    // output first, so the references must be rewritten to `$0` and `$1`.
    assert!(
        ir.contains(r#"call i64 asm sideeffect "movq $0, $1", "={rax},{rdi}""#),
        "template references must follow LLVM constraint order, got:\n{ir}"
    );
}

#[test]
fn asm_operand_registers_must_exist_on_the_target_architecture() {
    let source_for = |target: Target, register: &str| {
        let template = match target.arch() {
            ysa_target::TargetArch::X86_64 => "movq $$42, $0",
            _ => "mov $0, #42",
        };
        format!(
            "main :: proc() i64 {{\n    v : mut i64 = 0\n    @asm([\"{template}\"], [out (\"{register}\") v], [])\n    return v\n}}\n"
        )
    };
    for (target, register, valid) in [
        (Target::LINUX_X86_64, "rax", true),
        (Target::LINUX_X86_64, "eax", false),
        (Target::LINUX_X86_64, "zz1", false),
        (Target::LINUX_AARCH64, "x0", true),
        (Target::LINUX_AARCH64, "rdi", false),
    ] {
        let analysis = analyze(&parse(&source_for(target, register)).module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{register}: front-end diagnostics must stay empty"
        );
        let mut mir = lower_to_mir(&analysis.module).required();
        mir.source_path = Some("asm-register.ysa".to_string());
        if !valid {
            mir.functions[0].canonical_path.module =
                ModuleKey::SourcePath(Arc::from("imported-asm-register.ysa"));
        }
        let options = CodegenOptions {
            target,
            ..CodegenOptions::default()
        };
        let result = emit_object(&mir, &options);
        assert_eq!(
            result.is_ok(),
            valid,
            "{register} on {}: expected {}",
            target.name(),
            if valid { "acceptance" } else { "rejection" }
        );
        if let Err(failure) = result {
            assert_eq!(
                failure.source_path.as_deref(),
                Some("imported-asm-register.ysa")
            );
        }
    }
}

#[test]
fn freestanding_options_omit_the_entry_wrapper() {
    let source = concat!("main :: proc() i64 {\n", "    return 7\n", "}\n",);
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let hosted = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    assert!(
        hosted.contains("ysa_main_entry"),
        "hosted codegen must define the entry wrapper"
    );
    let options = CodegenOptions {
        entry: EntryOptions {
            wrapper: false,
            kernel_start: false,
            kernel_runtime: KernelRuntime::Disabled,
        },
        ..CodegenOptions::default()
    };
    let freestanding = emit_llvm_ir(&mir, &options).required();
    assert!(
        !freestanding.contains("ysa_main_entry"),
        "freestanding codegen must not reference the entry wrapper or its runtime registration:\n{freestanding}"
    );
}

#[test]
fn volatile_accesses_are_marked_volatile_in_llvm_ir() {
    let source = concat!(
        "pub main :: proc() i64 {\n",
        "    v : mut i64 = 0\n",
        "    p : ^mut i64 = ^v\n",
        "    @volatileStore(p, 7)\n",
        "    r : i64 = @volatileLoad(p)\n",
        "    return r - 7\n",
        "}\n",
    );
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    assert!(ir.contains("load volatile"), "{ir}");
    assert!(ir.contains("store volatile"), "{ir}");
}

#[test]
fn byte_mem_set_lowers_to_the_llvm_memset_intrinsic() {
    let source = concat!(
        "fill :: proc(dst: []mut u8) void {\n",
        "    @memSet(dst, 65)\n",
        "}\n",
        "\n",
        "buf : [16]u8 = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]\n",
        "\n",
        "pub main :: proc() i64 {\n",
        "    fill(buf[..])\n",
        "    return 0\n",
        "}\n",
    );
    let analysis = analyze(&parse(source).module);
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).required();
    assert!(
        ir.contains("@llvm.memset"),
        "@memSet on bytes must lower to the llvm.memset intrinsic:\n{ir}"
    );
}

trait RequiredBackendResult<T> {
    fn required(self) -> T;
}

impl<T, E: std::fmt::Debug> RequiredBackendResult<T> for Result<T, E> {
    fn required(self) -> T {
        match self {
            Ok(value) => value,
            Err(error) => panic!("expected successful backend result: {error:?}"),
        }
    }
}

#[test]
fn kernel_argument_startup_defines_its_allocator_before_use() {
    let analysis = analyze(
        &parse("main :: proc(args: []string) i32 { return @intCast(i32, args.len) }").module,
    );
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    for target in [Target::LINUX_X86_64, Target::LINUX_AARCH64] {
        let ir = emit_llvm_ir(
            &mir,
            &CodegenOptions {
                target,
                entry: EntryOptions {
                    wrapper: true,
                    kernel_start: true,
                    kernel_runtime: KernelRuntime::Defined,
                },
                ..CodegenOptions::default()
            },
        )
        .required();
        assert!(ir.contains("@ysa_kernel_calloc_raw"));
        assert!(ir.contains("@ysa_main_entry(i64"));
    }
}

#[test]
fn native_calls_preserve_declared_integer_widths_across_call_sites() {
    let analysis = analyze(
        &parse(
            r#"
        native :: @extern(.c, "native_widths", proc(value: i32, flag: u16) i32)
        constant :: proc() i32 { return native(0, 1) }
        variable :: proc(value: i32, flag: u16) i32 { return native(value, flag) }
    "#,
        )
        .module,
    );
    assert!(
        analysis.diagnostics.is_empty(),
        "{:?}",
        analysis.diagnostics
    );
    let mir = lower_to_mir(&analysis.module).required();
    for target in [
        Target::LINUX_X86_64,
        Target::LINUX_AARCH64,
        Target::WINDOWS_X86_64,
    ] {
        let ir = emit_llvm_ir(
            &mir,
            &CodegenOptions {
                target,
                ..CodegenOptions::default()
            },
        )
        .required();
        assert!(ir.contains("declare i32 @native_widths(i32, i16)"), "{ir}");
        assert!(ir.contains("call i32 @native_widths(i32 0, i16 1)"), "{ir}");
    }
}

#[test]
fn gc_calls_through_native_helpers_support_aggregate_results() {
    let source = r#"
        abs :: @extern(.c, "abs", proc(value: i32) i32)
        Result :: struct { first: i32, second: i64, third: i64 }
        helper :: proc(value: i32) Result {
            return Result.{first: abs(value), second: 2, third: 3}
        }
        main :: proc() i32 {
            @withGC()
            live :: @createGC().allocator().create(i32)
            live^ = 42
            result := helper(-1)
            return live^ + result.first
        }
    "#;
    let analyzed = analyze(&parse(source).module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let mir = lower_to_mir(&analyzed.module).required();
    for target in [
        Target::LINUX_X86_64,
        Target::LINUX_AARCH64,
        Target::WINDOWS_X86_64,
    ] {
        for optimize in [false, true] {
            let options = CodegenOptions {
                target,
                optimize,
                ..CodegenOptions::default()
            };
            let ir = emit_llvm_ir(&mir, &options).required();
            assert!(ir.contains("__ysa_gc_result"), "{ir}");
            assert!(!emit_object(&mir, &options).required().is_empty());
        }
    }
}
