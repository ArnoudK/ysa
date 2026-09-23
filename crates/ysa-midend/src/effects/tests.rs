use super::*;
use std::sync::Arc;
use ysa_mir::PlaceProjections;
use ysa_mir::{
    BasicBlock, BasicBlockId, CallAbi, CallTarget, Constant, Local, LocalId, MirFunction,
    MirStructTable, Operand, Place, PlaceIndex, Projection, Rvalue, SourceInfo, Statement,
    Terminator,
};
use ysa_sema::{AllocatorKind, CanonicalPath, ModuleKey, Type};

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

fn function(name: &str, statements: Vec<Statement>) -> MirFunction {
    MirFunction {
        name: name.into(),
        canonical_path: CanonicalPath::new(ModuleKey::SourcePath("effects.ysa".into())).child(name),
        source: None,
        export: None,
        gc_enabled: false,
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

fn module(functions: Vec<MirFunction>) -> MirModule {
    MirModule {
        source_path: Some("effects.ysa".into()),
        line_starts: vec![0],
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

fn allocation(offset: usize) -> Statement {
    eval(Rvalue::Alloc {
        source: source(offset),
        allocator_value: Operand::Const(Constant::Allocator(AllocatorKind::C)),
        ty: Type::Pointer {
            pointee: Type::U8.into(),
            mutable: true,
            gc_managed: false,
            allocator: Some(AllocatorKind::C),
        },
        element_ty: Type::U8,
        count: Operand::Const(Constant::Int(1)),
    })
}

#[test]
fn effects_propagate_through_cycles_with_shortest_located_witnesses() {
    let mir = module(vec![
        function("main", vec![call(1, 10), call(3, 11)]),
        function("cycle_a", vec![call(2, 20)]),
        function("cycle_b", vec![call(1, 30), call(3, 31)]),
        function("allocate", vec![allocation(40)]),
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
            .all(|function| function.transitive.contains(RuntimeEffect::Allocation))
    );
    let Some(trace) = effects.trace(FunctionId(0), RuntimeEffect::Allocation) else {
        panic!("missing witness");
    };
    assert_eq!(trace.calls.len(), 1);
    assert_eq!(trace.calls[0].span, source(11).span);
    assert_eq!(trace.operation.function, FunctionId(3));
    assert_eq!(trace.operation.span, source(40).span);
    assert!(
        effects
            .trace(FunctionId(0), RuntimeEffect::ExternalCall)
            .is_none()
    );
    assert!(
        effects
            .trace(FunctionId(99), RuntimeEffect::Allocation)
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
    let native = eval(Rvalue::Call {
        source: source(20),
        ty: Type::Unit,
        callee: CallTarget::Extern("application_allocator".into()),
        abi: CallAbi::NativeC,
        safepoint: false,
        args: Box::default(),
        params: Vec::new().into(),
    });
    let effects = analyze(&module(vec![caller, function("native", vec![native])]));
    let effects = effects.functions[0].transitive;
    assert!(effects.has_unknown_effects());
    assert!(effects.contains(RuntimeEffect::ExternalCall));
    assert!(effects.contains(RuntimeEffect::IndirectCall));
    assert!(!effects.contains(RuntimeEffect::Allocation));
}

#[test]
fn effects_ignore_unreachable_blocks_but_keep_global_assembly_unknown() {
    let mut root = function("main", Vec::new());
    root.blocks.push(BasicBlock {
        id: BasicBlockId(1),
        statements: vec![allocation(20), call(0, 21)],
        terminator: Terminator::Return {
            source: Some(source(22)),
            value: None,
        },
    });
    let mut mir = module(vec![root]);
    mir.global_asm.push(".text".into());
    let effects = analyze(&mir);
    assert!(effects.functions[0].transitive.iter().next().is_none());
    assert!(effects.recursive_components.is_empty());
    assert!(effects.has_global_assembly);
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
                gc_managed: false,
                allocator: None,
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
    functions[1].transitive.insert(RuntimeEffect::Allocation);
    graph::propagate(&mut functions);
    assert!(functions[0].transitive.contains(RuntimeEffect::Allocation));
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
                vec![allocation(20)]
            } else {
                vec![call(index + 1, 10)]
            },
        ));
    }
    let effects = analyze(&module(functions));
    assert!(
        effects.functions[0]
            .transitive
            .contains(RuntimeEffect::Allocation)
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

#[test]
fn effects_distinguish_stack_storage_and_runtime_allocator_choices() {
    let mut stack = allocation(10);
    let Statement::Eval {
        value: Rvalue::Alloc {
            allocator_value,
            ty,
            ..
        },
        ..
    } = &mut stack
    else {
        panic!("allocation expected");
    };
    *allocator_value = Operand::Const(Constant::Allocator(AllocatorKind::Stack));
    *ty = Type::Pointer {
        pointee: Type::U8.into(),
        mutable: true,
        gc_managed: false,
        allocator: Some(AllocatorKind::Stack),
    };
    let mut dynamic = allocation(20);
    let Statement::Eval {
        value: Rvalue::Alloc {
            allocator_value, ..
        },
        ..
    } = &mut dynamic
    else {
        panic!("allocation expected");
    };
    *allocator_value = Operand::Copy(Place {
        local: LocalId(0),
        projections: PlaceProjections::default(),
    });
    let mut dynamic = function("dynamic", vec![dynamic]);
    dynamic.param_count = 1;
    dynamic.locals.push(Local {
        name: "allocator".into(),
        definition_span: Some(source(1).span),
        ty: Type::Allocator,
        mutable: false,
    });
    let effects = analyze(&module(vec![function("stack", vec![stack]), dynamic]));
    assert_eq!(
        effects.functions[0].transitive.iter().collect::<Vec<_>>(),
        vec![RuntimeEffect::StackAllocation]
    );
    for effect in [
        RuntimeEffect::StackAllocation,
        RuntimeEffect::Allocation,
        RuntimeEffect::Collection,
    ] {
        assert!(effects.functions[1].transitive.contains(effect));
    }
}
