use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlock, BasicBlockId, CallTarget, Constant, FunctionId, Local, LocalId, MirFunction,
    MirModule, MirStructTable, Operand, Place, PlaceIndex, PlaceProjections, Projection, Rvalue,
    Statement, Terminator,
};
use ysa_sema::{CanonicalPath, ModuleKey, Type};

use crate::optimize;

fn optimize_required(module: MirModule) -> MirModule {
    match optimize(module) {
        Ok(module) => module,
        Err(error) => panic!("test MIR must optimize: {error}"),
    }
}

#[test]
fn rejects_malformed_mir_before_optimization() {
    let module = MirModule {
        source_path: Some("malformed.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("malformed.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals: vec![],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![],
                terminator: Terminator::Return {
                    source: Some(ysa_mir::SourceInfo {
                        span: Span::new(4, 10),
                    }),
                    value: Some(Operand::Copy(Place {
                        local: LocalId(9),
                        projections: PlaceProjections::new(),
                    })),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };

    let Err(error) = optimize(module) else {
        panic!("expected malformed MIR optimization error");
    };
    assert_eq!(error.source_path.as_deref(), Some("malformed.ysa"));
    assert_eq!(error.span, Some(Span::new(4, 10)));
    assert!(error.message.contains("local 9 does not exist"));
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
fn removes_dead_pure_assignments_and_compacts_locals() {
    let module = MirModule {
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
            locals: vec![
                Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                },
                Local {
                    name: "unused".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                },
            ],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![
                    Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Const(Constant::Int(1)),
                        },
                    },
                    Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(1),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Const(Constant::Int(2)),
                        },
                    },
                ],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Copy(Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    })),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };

    let optimized = optimize_required(module);
    let function = &optimized.functions[0];

    assert_eq!(function.locals.len(), 1);
    assert_eq!(function.blocks[0].statements.len(), 1);
    assert_eq!(function.locals[0].name, "value");
}

#[test]
fn keeps_calls_assigned_to_dead_locals() {
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![
            MirFunction {
                name: "callee".to_string(),
                canonical_path: function_path("demo.ysa::callee"),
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
                        value: Some(Operand::Const(Constant::Int(1))),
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
                    name: "unused".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                }],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Call {
                            params: std::sync::Arc::from([]),
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            callee: CallTarget::Function(FunctionId(0)),
                            abi: ysa_mir::CallAbi::Ysa,
                            safepoint: false,
                            args: Box::new(ysa_mir::CallOperands::new()),
                        },
                    }],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Const(Constant::Int(0))),
                    },
                }],
                return_type: Type::I32,
            },
        ],
        global_asm: Vec::new(),
    };

    let optimized = optimize_required(module);
    let function = &optimized.functions[1];

    assert_eq!(function.locals.len(), 1);
    assert_eq!(function.blocks[0].statements.len(), 1);
}

#[test]
fn keeps_dead_gc_alloc_assignments() {
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("demo.ysa::main"),
            source: None,
            export: None,
            gc_enabled: true,
            param_count: 0,
            locals: vec![Local {
                name: "unused".to_string(),
                definition_span: None,
                ty: Type::Pointer {
                    pointee: Type::I32.into(),
                    mutable: true,
                    gc_managed: true,
                    allocator: Some(ysa_sema::AllocatorKind::Gc),
                },
                mutable: false,
            }],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Assign {
                    source: ysa_mir::SourceInfo {
                        span: Span::new(0, 0),
                    },
                    target: Place {
                        local: LocalId(0),
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Alloc {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        allocator_value: Operand::Const(Constant::Allocator(
                            ysa_sema::AllocatorKind::Gc,
                        )),
                        ty: Type::Pointer {
                            pointee: Type::I32.into(),
                            mutable: true,
                            gc_managed: true,
                            allocator: Some(ysa_sema::AllocatorKind::Gc),
                        },
                        element_ty: Type::I32,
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

    let optimized = optimize_required(module);
    let function = &optimized.functions[0];

    assert_eq!(function.locals.len(), 1);
    assert_eq!(function.blocks[0].statements.len(), 1);
    assert!(matches!(
        function.blocks[0].statements[0],
        Statement::Assign {
            value: Rvalue::Alloc { .. },
            ..
        }
    ));
}

#[test]
fn keeps_locals_used_only_in_index_projections() {
    let module = MirModule {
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
            locals: vec![
                Local {
                    name: "items".to_string(),
                    definition_span: None,
                    ty: Type::Slice {
                        element: Type::I32.into(),
                        zero_terminated: false,
                        mutable: true,
                        gc_managed: false,
                        allocator: None,
                    },
                    mutable: true,
                },
                Local {
                    name: "index".to_string(),
                    definition_span: None,
                    ty: Type::U64,
                    mutable: false,
                },
            ],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![
                    Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(1),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::Use {
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::U64,
                            operand: Operand::Const(Constant::Int(0)),
                        },
                    },
                    Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: vec![Projection::Index(PlaceIndex::Local(LocalId(1)))]
                                .into(),
                        },
                        value: Rvalue::Use {
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Const(Constant::Int(7)),
                        },
                    },
                ],
                terminator: Terminator::Return {
                    source: None,
                    value: Some(Operand::Const(Constant::Int(0))),
                },
            }],
            return_type: Type::I32,
        }],
        global_asm: Vec::new(),
    };

    let optimized = optimize_required(module);
    let function = &optimized.functions[0];

    assert_eq!(function.locals.len(), 2);
    assert!(matches!(
        function.blocks[0].statements[1],
        Statement::Assign {
            target: Place {
                ref projections,
                ..
            },
            ..
        } if matches!(projections.as_slice(), [Projection::Index(PlaceIndex::Local(LocalId(1)))])
    ));
}

#[test]
fn preserves_deref_projections_when_compacting_locals() {
    let module = MirModule {
        source_path: Some("demo.ysa".to_string()),
        line_starts: vec![0],
        structs: MirStructTable::new(),
        functions: vec![MirFunction {
            name: "main".to_string(),
            canonical_path: function_path("demo.ysa::main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 1,
            locals: vec![
                Local {
                    name: "ptr".to_string(),
                    definition_span: None,
                    ty: Type::Pointer {
                        pointee: Type::I32.into(),
                        mutable: true,
                        gc_managed: false,
                        allocator: None,
                    },
                    mutable: false,
                },
                Local {
                    name: "tmp".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: false,
                },
            ],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![Statement::Assign {
                    source: ysa_mir::SourceInfo {
                        span: Span::new(0, 0),
                    },
                    target: Place {
                        local: LocalId(1),
                        projections: PlaceProjections::new(),
                    },
                    value: Rvalue::Use {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        ty: Type::I32,
                        operand: Operand::Copy(Place {
                            local: LocalId(0),
                            projections: vec![Projection::Deref].into(),
                        }),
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
        }],
        global_asm: Vec::new(),
    };

    let optimized = optimize_required(module);
    let function = &optimized.functions[0];
    let Statement::Assign { value, .. } = &function.blocks[0].statements[0] else {
        panic!("expected assignment");
    };
    let Rvalue::Use { operand, .. } = value else {
        panic!("expected use rvalue");
    };
    let Operand::Copy(place) = operand else {
        panic!("expected copy operand");
    };

    assert_eq!(place.local, LocalId(0));
    assert_eq!(place.projections.as_slice(), &[Projection::Deref]);
}

#[test]
fn keeps_pointer_bindings_used_only_through_projection_targets() {
    let module = MirModule {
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
            locals: vec![
                Local {
                    name: "ptr".to_string(),
                    definition_span: None,
                    ty: Type::Pointer {
                        pointee: Type::I32.into(),
                        mutable: true,
                        gc_managed: false,
                        allocator: None,
                    },
                    mutable: false,
                },
                Local {
                    name: "value".to_string(),
                    definition_span: None,
                    ty: Type::I32,
                    mutable: true,
                },
            ],
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements: vec![
                    Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: PlaceProjections::new(),
                        },
                        value: Rvalue::AddressOf {
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::Pointer {
                                pointee: Type::I32.into(),
                                mutable: true,
                                gc_managed: false,
                                allocator: None,
                            },
                            place: Place {
                                local: LocalId(1),
                                projections: PlaceProjections::new(),
                            },
                        },
                    },
                    Statement::Assign {
                        source: ysa_mir::SourceInfo {
                            span: Span::new(0, 0),
                        },
                        target: Place {
                            local: LocalId(0),
                            projections: vec![Projection::Deref].into(),
                        },
                        value: Rvalue::Use {
                            source: ysa_mir::SourceInfo {
                                span: Span::new(0, 0),
                            },
                            ty: Type::I32,
                            operand: Operand::Const(Constant::Int(77)),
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

    let optimized = optimize_required(module);
    let function = &optimized.functions[0];
    assert_eq!(function.locals.len(), 2);
    assert_eq!(function.blocks[0].statements.len(), 2);
}
