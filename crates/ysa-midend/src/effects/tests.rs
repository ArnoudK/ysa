use super::*;
use std::sync::Arc;
use ysa_mir::PlaceProjections;
use ysa_mir::{
    BasicBlock, BasicBlockId, CallAbi, CallTarget, Constant, Local, LocalId, MirFunction,
    MirGlobalAsm, MirStructTable, Operand, Place, PlaceIndex, Projection, Rvalue, SourceInfo,
    Statement, Terminator,
};
use ysa_sema::{CanonicalPath, ModuleKey, RecursionContract, Type};

fn source(offset: usize) -> SourceInfo {
    SourceInfo {
        span: Span::new(offset, offset + 1),
    }
}

fn eval(value: Rvalue) -> Statement {
    Statement::Eval {
        source: *value.source(),
        value,
    }
}

fn call(target: u32, offset: usize) -> Statement {
    eval(Rvalue::Call {
        source: source(offset),
        ty: Type::Unit,
        callee: CallTarget::Function(FunctionId(target)),
        abi: CallAbi::Ysa,
        safepoint: false,
        args: Box::default(),
        params: Vec::new().into(),
    })
}

fn extern_call(symbol: &str, contract: RecursionContract, offset: usize) -> Statement {
    eval(Rvalue::Call {
        source: source(offset),
        ty: Type::Unit,
        callee: CallTarget::Extern {
            symbol: symbol.into(),
            contract,
        },
        abi: CallAbi::NativeC,
        safepoint: false,
        args: Box::default(),
        params: Vec::new().into(),
    })
}

fn global_asm(text: &str, contract: RecursionContract) -> MirGlobalAsm {
    MirGlobalAsm {
        text: text.into(),
        contract,
    }
}

fn asm(offset: usize, contract: RecursionContract) -> Statement {
    Statement::Asm {
        source: source(offset),
        template: "syscall".into(),
        operands: Vec::new(),
        clobbers: vec!["memory".into()],
        noreturn: false,
        contract,
    }
}

fn function(name: &str, statements: Vec<Statement>) -> MirFunction {
    MirFunction {
        name: name.into(),
        canonical_path: CanonicalPath::new(ModuleKey::SourcePath("effects.ysa".into())).child(name),
        source: None,
        export: None,
        gc_enabled: statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Eval {
                    value: Rvalue::GcEnable { .. },
                    ..
                }
            )
        }),
        param_count: 0,
        locals: Vec::new(),
        return_type: Type::Unit,
        blocks: vec![BasicBlock {
            id: BasicBlockId(0),
            statements,
            terminator: Terminator::Return {
                source: Some(source(99)),
                value: None,
            },
        }],
    }
}

fn module(mut functions: Vec<MirFunction>) -> MirModule {
    loop {
        let enabled: Vec<_> = functions
            .iter()
            .map(|function| function.gc_enabled)
            .collect();
        let mut changed = false;
        for function in &mut functions {
            for block in &mut function.blocks {
                for statement in &mut block.statements {
                    if let Statement::Eval {
                        value:
                            Rvalue::Call {
                                callee: CallTarget::Function(target),
                                safepoint,
                                ..
                            },
                        ..
                    } = statement
                    {
                        *safepoint = enabled.get(target.0 as usize).copied().unwrap_or(false);
                        if *safepoint && !function.gc_enabled {
                            function.gc_enabled = true;
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    MirModule {
        source_path: Some("effects.ysa".into()),

        structs: MirStructTable::new(),
        functions,
        global_asm: Vec::new(),
    }
}

fn analyze(module: &MirModule) -> RuntimeEffects {
    match analyze_runtime_effects(module) {
        Ok(effects) => effects,
        Err(error) => panic!("invalid test module: {error}"),
    }
}

fn collection(offset: usize) -> Statement {
    eval(Rvalue::GcEnable {
        source: source(offset),
    })
}

#[test]
fn effects_propagate_through_cycles_with_shortest_located_witnesses() {
    let mir = module(vec![
        function("main", vec![call(1, 10), call(3, 11)]),
        function("cycle_a", vec![call(2, 20)]),
        function("cycle_b", vec![call(1, 30), call(3, 31)]),
        function("collect", vec![collection(40)]),
    ]);
    let effects = analyze(&mir);
    assert_eq!(
        effects.recursive_components,
        vec![vec![FunctionId(1), FunctionId(2)]]
    );
    assert!(
        effects
            .functions
            .iter()
            .all(|function| function.transitive.contains(RuntimeEffect::Collection))
    );
    let Some(trace) = effects.trace(FunctionId(0), RuntimeEffect::Collection) else {
        panic!("missing witness");
    };
    // Calling a GC procedure is itself a safepoint and can collect locally.
    assert!(trace.calls.is_empty());
    assert_eq!(trace.operation.function, FunctionId(0));
    assert_eq!(trace.operation.span, source(10).span);
    assert!(
        effects
            .trace(FunctionId(0), RuntimeEffect::ExternalCall)
            .is_none()
    );
    assert!(
        effects
            .trace(FunctionId(99), RuntimeEffect::Collection)
            .is_none()
    );
}

#[test]
fn effects_preserve_unknown_native_and_indirect_boundaries() {
    let callable = Type::Proc {
        params: Arc::default(),
        return_type: Type::Unit.into(),
    };
    let mut caller = function("main", vec![call(1, 5)]);
    caller.param_count = 1;
    caller.locals.push(Local {
        name: "callback".into(),
        definition_span: Some(source(1).span),
        ty: callable,
        mutable: false,
    });
    caller.blocks[0].statements.push(eval(Rvalue::CallPtr {
        source: source(6),
        ty: Type::Unit,
        callee: Operand::Copy(Place {
            local: LocalId(0),
            projections: PlaceProjections::default(),
        }),
        params: Arc::default(),
        return_type: Type::Unit,
        args: Box::default(),
    }));
    let native = extern_call("application_allocator", RecursionContract::Unknown, 20);
    let effects = analyze(&module(vec![caller, function("native", vec![native])]));
    let effects = effects.functions[0].transitive;
    assert!(effects.has_unknown_effects());
    assert!(effects.contains(RuntimeEffect::ExternalCall));
    assert!(effects.contains(RuntimeEffect::IndirectCall));
    assert!(!effects.contains(RuntimeEffect::Collection));
}

#[test]
fn trusted_recursion_contracts_settle_only_the_call_stack_question() {
    let mut root = function(
        "main",
        vec![
            extern_call("ysa_mmap", RecursionContract::NonRecursive, 5),
            asm(7, RecursionContract::NonRecursive),
        ],
    );
    root.blocks.push(BasicBlock {
        id: BasicBlockId(1),
        statements: Vec::new(),
        terminator: Terminator::Return {
            source: Some(source(8)),
            value: None,
        },
    });
    let mut mir = module(vec![root]);
    mir.global_asm
        .push(global_asm(".text", RecursionContract::NonRecursive));
    let effects = analyze(&mir);
    let summary = &effects.functions[0];

    assert!(summary.recursion_sites.is_empty());
    assert!(!effects.has_uncontracted_global_asm);
    // The boundary's other effects stay unknown.
    assert!(summary.transitive.has_unknown_effects());
    assert!(summary.transitive.contains(RuntimeEffect::ExternalCall));
    assert!(summary.transitive.contains(RuntimeEffect::Assembly));
}

#[test]
fn uncontracted_boundaries_record_their_recursion_cause() {
    let mut root = function(
        "main",
        vec![
            extern_call("ysa_mmap", RecursionContract::Unknown, 5),
            asm(7, RecursionContract::Unknown),
        ],
    );
    root.blocks.push(BasicBlock {
        id: BasicBlockId(1),
        statements: Vec::new(),
        terminator: Terminator::Return {
            source: Some(source(8)),
            value: None,
        },
    });
    let mut mir = module(vec![root]);
    mir.global_asm
        .push(global_asm(".text", RecursionContract::Unknown));
    let effects = analyze(&mir);
    let causes = effects.functions[0]
        .recursion_sites
        .iter()
        .map(|site| site.cause)
        .collect::<Vec<_>>();

    assert_eq!(
        causes,
        [RecursionCause::NativeCall, RecursionCause::Assembly]
    );
    assert!(effects.has_uncontracted_global_asm);
    // A pointer call has no declaration site for a contract.
    assert!(
        RecursionCause::UnresolvedProcedurePointer
            .explanation()
            .contains("procedure-pointer")
    );
    assert!(
        RecursionCause::UnresolvedProtocolCall
            .explanation()
            .contains("protocol call")
    );
}

#[test]
fn effects_ignore_unreachable_blocks_but_keep_global_assembly_unknown() {
    let mut root = function("main", Vec::new());
    root.gc_enabled = true;
    root.blocks.push(BasicBlock {
        id: BasicBlockId(1),
        statements: vec![collection(20), call(0, 21)],
        terminator: Terminator::Return {
            source: Some(source(22)),
            value: None,
        },
    });
    let mut mir = module(vec![root]);
    mir.global_asm
        .push(global_asm(".text", RecursionContract::Unknown));
    let effects = analyze(&mir);
    assert!(effects.functions[0].transitive.iter().next().is_none());
    assert!(effects.recursive_components.is_empty());
    assert!(effects.has_uncontracted_global_asm);
}

#[test]
fn effects_distinguish_local_array_updates_from_reference_writes() {
    let mut root = function("main", Vec::new());
    root.param_count = 2;
    root.locals = vec![
        Local {
            name: "array".into(),
            definition_span: Some(source(1).span),
            mutable: true,
            ty: Type::FixedArray {
                element: Type::U8.into(),
                len: 1,
            },
        },
        Local {
            name: "pointer".into(),
            definition_span: Some(source(2).span),
            mutable: false,
            ty: Type::Pointer {
                pointee: Type::U8.into(),
                mutable: true,
            },
        },
    ];
    for (local, projection, offset) in [
        (0, Projection::Index(PlaceIndex::Const(0)), 10),
        (1, Projection::Deref, 20),
    ] {
        root.blocks[0].statements.push(Statement::Assign {
            source: source(offset),
            target: Place {
                local: LocalId(local),
                projections: vec![projection].into(),
            },
            value: Rvalue::Use {
                source: source(offset),
                ty: Type::U8,
                operand: Operand::Const(Constant::Int(1)),
            },
        });
    }
    let effects = analyze(&module(vec![root]));
    assert_eq!(
        effects.functions[0].direct,
        vec![EffectSite {
            function: FunctionId(0),
            span: source(20).span,
            effect: RuntimeEffect::ReferenceWrite
        }]
    );
}

#[test]
fn effects_do_not_follow_worker_entries_as_call_stack_recursion() {
    // The solver consumes already-classified edges; worker effects propagate across stacks.
    let mut functions = vec![FunctionEffects::default(), FunctionEffects::default()];
    functions[0].calls.push(EffectCall {
        caller: FunctionId(0),
        callee: FunctionId(1),
        span: source(1).span,
        kind: EffectCallKind::ThreadEntry,
    });
    functions[1].calls.push(EffectCall {
        caller: FunctionId(1),
        callee: FunctionId(0),
        span: source(2).span,
        kind: EffectCallKind::Call,
    });
    functions[1].transitive.insert(RuntimeEffect::Collection);
    graph::propagate(&mut functions);
    assert!(functions[0].transitive.contains(RuntimeEffect::Collection));
    assert!(graph::recursive_components(&functions).is_empty());
}

#[test]
fn effects_handle_deep_call_graphs_without_recursive_compiler_calls() {
    let count = 10_000;
    let mut functions = Vec::new();
    for index in 0..count {
        functions.push(function(
            &format!("f{index}"),
            if index + 1 == count {
                vec![collection(20)]
            } else {
                vec![call(index + 1, 10)]
            },
        ));
    }
    let effects = analyze(&module(functions));
    assert!(
        effects.functions[0]
            .transitive
            .contains(RuntimeEffect::Collection)
    );
    assert!(effects.recursive_components.is_empty());
}

#[test]
fn effects_reject_invalid_call_targets_with_source_spans() {
    let mir = module(vec![function("main", vec![call(9, 10)])]);
    let Err(error) = analyze_runtime_effects(&mir) else {
        panic!("malformed MIR accepted");
    };
    assert_eq!(error.span, Some(source(10).span));
    assert_eq!(error.source_path.as_deref(), Some("effects.ysa"));
}
