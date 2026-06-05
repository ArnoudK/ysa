use std::collections::HashMap;
use std::sync::Arc;

use ysa_mir::{
    BasicBlock, BasicBlockId, CallAbi, Constant, Local, LocalId, MirAggregateKind, MirFunction,
    MirModule, MirStruct, Operand, Place, PlaceProjections, Projection, Rvalue, SourceInfo,
    Statement, Terminator, lower_to_mir,
};
use ysa_sema::{AggregateType, BinaryOp, DeclId, ModuleKey, Type, analyze};
use ysa_syntax::parse;

use super::{
    CodegenOptions, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel, Target, emit_llvm_ir,
    emit_object,
};

fn aggregate(name: &str) -> Type {
    Type::Aggregate(AggregateType {
        decl_id: DeclId(1),
        module_key: Some(ysa_sema::ModuleKey::SourcePath(
            "test.ysa".to_string().into(),
        )),
        name: name.into(),
    })
}

#[test]
fn linux_targets_map_to_expected_llvm_triples() {
    assert_eq!(
        Target::LINUX_X86_64.llvm_triple(),
        "x86_64-unknown-linux-gnu"
    );
    assert_eq!(
        Target::LINUX_AARCH64.llvm_triple(),
        "aarch64-unknown-linux-gnu"
    );
}

#[test]
fn linux_targets_use_64_bit_pointers() {
    assert_eq!(Target::LINUX_X86_64.pointer_size(), 8);
    assert_eq!(Target::LINUX_AARCH64.pointer_size(), 8);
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
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("target triple = \"x86_64-unknown-linux-gnu\""));
    assert!(ir.contains("define i32 @\"demo.ysa::add_one\"(i32"));
    assert!(ir.contains("define i32 @\"demo.ysa::main\"()"));
    assert!(ir.contains("call { i32, i1 } @llvm.sadd.with.overflow.i32"));
    assert!(ir.contains("call i32 @\"demo.ysa::add_one\""));
}

#[test]
fn emits_llvm_ir_for_gc_allocations_across_calls() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();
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
    assert!(
        ir.contains("llvm.experimental.gc.result.i32") || ir.contains("llvm.gc.result"),
        "{ir}"
    );
    assert!(statepoint_count >= 2, "{ir}");
    assert!(
        ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
        "{ir}"
    );
    assert!(ir.contains("ysa_gc_write_barrier"), "{ir}");
    assert!(
        !ir.contains("i64 2882400000, i32 0, ptr elementtype(i32 ()) @\"<memory>::bump\""),
        "{ir}"
    );
}

#[test]
fn leaves_non_gc_calls_out_of_statepoint_rewrite() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

    assert!(ir.contains("\"gc-leaf-function\""), "{ir}");
    assert!(
        ir.contains("%call = call i32 @\"<memory>::bump\"()"),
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
    assert!(!ir.contains("gc.result.i32"), "{ir}");
}

#[test]
fn leaves_runtime_gc_thread_hooks_out_of_non_gc_modules() {
    let source = r#"
            bump :: proc() i32 {
                return 1
            }

            main :: proc() i32 {
                return bump()
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

    assert!(!ir.contains("ysa_gc_register_current_thread"), "{ir}");
    assert!(!ir.contains("ysa_gc_unregister_current_thread"), "{ir}");
    assert!(!ir.contains("gc \"statepoint-example\""), "{ir}");
}

#[test]
fn emits_llvm_ir_for_gc_collect_calls() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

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
    assert!(ir.contains("ysa_gc_write_barrier"), "{ir}");
    assert!(
        !ir.contains("i64 2882400000, i32 0, ptr elementtype(i64 ()) @ysa_gc_collect"),
        "{ir}"
    );
}

#[test]
fn skips_write_barrier_for_stack_local_gc_pointer_assignments() {
    let source = r#"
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
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

    assert!(
        ir.contains("gc.relocate") || ir.contains("experimental.gc.relocate"),
        "{ir}"
    );
    assert!(!ir.contains("call void @ysa_gc_write_barrier"), "{ir}");
}

#[test]
fn lowers_gc_enabled_functions_without_gc_allocations() {
    let source = r#"
            main :: proc() i32 {
                @withGC()
                return 5
            }
        "#;
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module);
    let ir = emit_llvm_ir(&mir, &CodegenOptions::default()).unwrap();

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
    let mut structs = HashMap::new();
    structs.insert(
        (
            ysa_sema::ModuleKey::SourcePath("test.ysa".to_string().into()),
            DeclId(1),
        ),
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
            canonical_name: "test.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();

    assert!(
        ir.contains("declare void @ysa_gc_mark_edge(ptr, ptr)"),
        "{ir}"
    );
    assert!(ir.contains("define void @ysa_gc_trace_"), "{ir}");
    assert!(ir.contains("call void @ysa_gc_mark_edge"), "{ir}");
    assert!(ir.contains("ptr @ysa_gc_trace_"), "{ir}");
}

#[test]
fn emits_llvm_ir_with_debug_metadata() {
    let module = demo_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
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
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "flag".to_string(),
            canonical_name: "sig.ysa::flag".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("!DISubprogram(name: \"flag\""));
    assert!(ir.contains("!DISubroutineType(flags: DIFlagPublic, types: !"));
    assert!(ir.contains("!DIBasicType(name: \"bool\""));
}

#[test]
fn emits_llvm_ir_with_lexical_block_for_local_scope() {
    let module = MirModule {
        source_path: Some("scope.ysa".to_string()),
        line_starts: vec![0, 8],
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "scope.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("distinct !DILexicalBlock(scope: !"));
    assert!(ir.contains("line: 2, column: 1"));
    assert!(ir.contains("!DILocalVariable(name: \"inner\", scope: !"));
}

#[test]
fn emits_llvm_ir_for_switch_control_flow() {
    let module = switch_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("switch i1"));
}

#[test]
fn emits_llvm_ir_for_string_match_control_flow() {
    let module = string_match_module();
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("call i32 @memcmp"));
    assert!(ir.contains("str_match_check_0"));
}

#[test]
fn emits_object_for_x86_64() {
    let module = demo_module();
    let object = emit_object(&module, &CodegenOptions::default()).unwrap();
    assert!(!object.is_empty());
}

#[test]
fn emits_object_for_aarch64() {
    let module = demo_module();
    let options = CodegenOptions {
        target: Target::LINUX_AARCH64,
        ..CodegenOptions::default()
    };
    let object = emit_object(&module, &options).unwrap();
    assert!(!object.is_empty());
}

fn demo_module() -> MirModule {
    MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: HashMap::new(),
        functions: vec![
            MirFunction {
                name: "add_one".to_string(),
                canonical_name: "demo.ysa::add_one".to_string(),
                gc_enabled: false,
                param_count: 1,
                locals: vec![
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
                ],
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
                canonical_name: "demo.ysa::main".to_string(),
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
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            ty: Type::I32,
                            callee: "demo.ysa::add_one".to_string(),
                            abi: CallAbi::Ysa,
                            safepoint: false,
                            args: vec![Operand::Const(Constant::Int(41))].into(),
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
    }
}

fn string_match_module() -> MirModule {
    MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "demo.ysa::main".to_string(),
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
    }
}

fn switch_module() -> MirModule {
    MirModule {
        source_path: Some("switch.ysa".to_string()),
        line_starts: vec![0],
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "switch.ysa::main".to_string(),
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
    }
}

#[test]
fn emits_llvm_ir_for_structs() {
    let mut structs = HashMap::new();
    structs.insert(
        (
            ModuleKey::SourcePath("test.ysa".to_string().into()),
            DeclId(1),
        ),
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
            canonical_name: "vec2.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("%Vec2 = type { i32, i32 }"));
    assert!(ir.contains("getelementptr inbounds"));
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"Vec2\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"x\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"y\""));
}

#[test]
fn emits_llvm_ir_with_tag_debug_field_metadata() {
    let mut structs = HashMap::new();
    structs.insert(
        (
            ModuleKey::SourcePath("tag.ysa".to_string().into()),
            DeclId(1),
        ),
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
            canonical_name: "tag.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"MyTag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"num\""));
}

#[test]
fn emits_llvm_ir_with_option_debug_field_metadata() {
    let module = MirModule {
        source_path: Some("option.ysa".to_string()),
        line_starts: vec![0],
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "option.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"?i32\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"tag\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"some\""));
}

#[test]
fn emits_llvm_ir_with_error_union_debug_field_metadata() {
    let mut structs = HashMap::new();
    structs.insert(
        (
            ModuleKey::SourcePath("result.ysa".to_string().into()),
            DeclId(1),
        ),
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
            canonical_name: "result.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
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
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "string.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"string\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"len\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"bytes\""));
}

#[test]
fn emits_llvm_ir_with_slice_debug_field_metadata() {
    let module = MirModule {
        source_path: Some("slice.ysa".to_string()),
        line_starts: vec![0],
        structs: HashMap::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_name: "slice.ysa::main".to_string(),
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
    };
    let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
    assert!(ir.contains("!DICompositeType(tag: DW_TAG_structure_type, name: \"[]i32\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"len\""));
    assert!(ir.contains("!DIDerivedType(tag: DW_TAG_member, name: \"ptr\""));
}
