use ysa_diagnostics::Span;
use ysa_mir::{
    BasicBlock, BasicBlockId, Constant, Local, LocalId, MirFunction, MirModule, MirStructTable,
    Operand, Place, PlaceIndex, PlaceProjections, Projection, Rvalue, SourceInfo, Statement,
    Terminator,
};
use ysa_sema::{CanonicalPath, ModuleKey, Type};

use crate::optimize;

const SOURCE: SourceInfo = SourceInfo {
    span: Span { start: 4, end: 10 },
};

fn place(local: u32) -> Place {
    Place {
        local: LocalId(local),
        projections: PlaceProjections::new(),
    }
}

fn copy(local: u32) -> Operand {
    Operand::Copy(place(local))
}

fn integer(value: i64) -> Operand {
    Operand::Const(Constant::Int(value))
}

fn local(name: &str, ty: Type) -> Local {
    Local {
        name: name.into(),
        definition_span: Some(SOURCE.span),
        ty,
        mutable: true,
    }
}

fn assign(target: Place, ty: Type, operand: Operand) -> Statement {
    Statement::Assign {
        source: SOURCE,
        target,
        value: Rvalue::Use {
            source: SOURCE,
            ty,
            operand,
        },
    }
}

fn module(locals: Vec<Local>, statements: Vec<Statement>, result: Operand) -> MirModule {
    MirModule {
        source_path: Some("demo.ysa".into()),

        structs: MirStructTable::new(),
        global_asm: vec![],
        functions: vec![MirFunction {
            name: "main".into(),
            canonical_path: CanonicalPath::new(ModuleKey::SourcePath("demo.ysa".into()))
                .child("main"),
            source: None,
            export: None,
            gc_enabled: false,
            param_count: 0,
            locals,
            blocks: vec![BasicBlock {
                id: BasicBlockId(0),
                statements,
                terminator: Terminator::Return {
                    source: Some(SOURCE),
                    value: Some(result),
                },
            }],
            return_type: Type::I32,
        }],
    }
}

fn optimize_required(module: MirModule) -> MirModule {
    optimize(module).unwrap_or_else(|error| panic!("test MIR must optimize: {error}"))
}

fn source_mir(source: &str) -> MirModule {
    source_mir_at(source, "<memory>")
}

/// Lowers `source` as the root module at `path`, so `main` lookup and error
/// locations use that path.
fn source_mir_at(source: &str, path: &str) -> MirModule {
    let parsed = ysa_syntax::parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = ysa_sema::analyze_with_module_key(
        &parsed.module,
        ysa_sema::ModuleKey::SourcePath(path.to_string().into()),
    );
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    ysa_mir::lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn rejects_malformed_mir_before_optimization() {
    let Err(error) = optimize(module(vec![], vec![], copy(9))) else {
        panic!("expected malformed MIR optimization error");
    };
    assert_eq!(error.source_path.as_deref(), Some("demo.ysa"));
    assert_eq!(error.span, Some(SOURCE.span));
    assert!(error.message.contains("local 9 does not exist"));
}

#[test]
fn removes_dead_dependencies_and_compacts_locals_in_place() {
    let input = module(
        vec![
            local("dead", Type::I32),
            local("value", Type::I32),
            local("dependent", Type::I32),
        ],
        vec![
            assign(place(0), Type::I32, integer(1)),
            assign(place(1), Type::I32, integer(42)),
            assign(place(2), Type::I32, copy(0)),
        ],
        copy(1),
    );
    let optimized = optimize_required(input);
    let function = &optimized.functions[0];
    assert_eq!(function.locals.len(), 1);
    assert_eq!(function.locals[0].name, "value");
    assert_eq!(function.blocks[0].statements.len(), 1);
    assert!(matches!(&function.blocks[0].terminator,
        Terminator::Return { value: Some(Operand::Copy(place)), .. } if place.local == LocalId(0)));
    assert_eq!(optimized, optimize_required(optimized.clone()));
}

#[test]
fn removes_unobserved_cycles_but_keeps_every_definition_of_a_live_local() {
    let statements = vec![
        assign(place(0), Type::I32, integer(0)),
        assign(place(1), Type::I32, copy(0)),
        assign(place(0), Type::I32, copy(1)),
        assign(place(1), Type::I32, copy(0)),
        assign(place(2), Type::I32, integer(7)),
        assign(place(3), Type::I32, integer(8)),
        assign(place(2), Type::I32, copy(3)),
    ];
    let optimized = optimize_required(module(
        (0..4)
            .map(|index| local(&index.to_string(), Type::I32))
            .collect(),
        statements,
        copy(2),
    ));
    assert_eq!(optimized.functions[0].locals.len(), 2);
    assert_eq!(optimized.functions[0].blocks[0].statements.len(), 3);
}

#[test]
fn follows_dependencies_across_blocks_without_reordering_them() {
    let mut input = module(vec![local("value", Type::I32)], vec![], integer(0));
    input.functions[0].blocks[0].terminator = Terminator::Goto {
        source: SOURCE,
        target: BasicBlockId(1),
    };
    input.functions[0].blocks.push(BasicBlock {
        id: BasicBlockId(1),
        statements: vec![assign(place(0), Type::I32, integer(42))],
        terminator: Terminator::Goto {
            source: SOURCE,
            target: BasicBlockId(2),
        },
    });
    input.functions[0].blocks.push(BasicBlock {
        id: BasicBlockId(2),
        statements: vec![],
        terminator: Terminator::Return {
            source: Some(SOURCE),
            value: Some(copy(0)),
        },
    });
    let optimized = optimize_required(input);
    assert_eq!(optimized.functions[0].blocks.len(), 3);
    assert_eq!(optimized.functions[0].blocks[1].statements.len(), 1);
}

#[test]
fn keeps_parameters_and_calls_assigned_to_dead_locals() {
    let optimized = optimize_required(source_mir(
        r#"
        native :: @extern(.c, "native", proc(value: i32) i32)
        main :: proc(unused: i32, value: i32) i32 {
            result :: native(value)
            return 0
        }
    "#,
    ));
    let function = &optimized.functions[0];
    assert_eq!(function.param_count, 2);
    assert_eq!(function.locals[0].name, "unused");
    assert!(
        function.blocks[0]
            .statements
            .iter()
            .any(|statement| matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Call { .. },
                    ..
                }
            ))
    );
}

#[test]
fn keeps_and_remaps_locals_used_only_in_index_projections() {
    let slice = Type::FixedArray {
        element: std::sync::Arc::new(Type::I32),
        len: 1,
    };
    let mut target = place(1);
    target
        .projections
        .push(Projection::Index(PlaceIndex::Local(LocalId(2))));
    let input = module(
        vec![
            local("unused", Type::I32),
            local("items", slice.clone()),
            local("index", Type::U64),
        ],
        vec![
            assign(place(0), Type::I32, integer(9)),
            Statement::Assign {
                source: SOURCE,
                target: place(1),
                value: Rvalue::ArraySplat {
                    source: SOURCE,
                    ty: slice,
                    value: integer(0),
                },
            },
            assign(place(2), Type::U64, integer(0)),
            assign(target, Type::I32, integer(7)),
        ],
        integer(0),
    );
    let optimized = optimize_required(input);
    let function = &optimized.functions[0];
    assert_eq!(function.locals.len(), 2);
    assert!(
        matches!(&function.blocks[0].statements[2], Statement::Assign { target, .. }
        if target.local == LocalId(0) && target.projections.as_slice() == [Projection::Index(PlaceIndex::Local(LocalId(1)))])
    );
}

#[test]
fn preserves_dereferences_and_pointer_bindings_used_only_in_targets() {
    let mut input = source_mir(
        r"
        main :: proc(pointer: ^mut i32) i32 {
            unused :: 99
            alias :: pointer
            alias^ = 42
            return alias^
        }
    ",
    );
    // The copy used as a store address is essential even if no plain read uses it.
    let optimized = optimize_required(input.clone());
    let function = &optimized.functions[0];
    assert!(function.blocks[0].statements.iter().any(|statement|
        matches!(statement, Statement::Assign { target, .. } if target.projections.contains(&Projection::Deref))));
    // A discarded dereference still performs a memory access.
    let block = &mut input.functions[0].blocks[0];
    block.terminator = Terminator::Return {
        source: Some(SOURCE),
        value: Some(integer(0)),
    };
    let optimized = optimize_required(input);
    assert!(optimized.functions[0].blocks[0].statements.iter().any(|statement|
        matches!(statement, Statement::Assign { value: Rvalue::Use { operand: Operand::Copy(place), .. }, .. }
            if place.projections.contains(&Projection::Deref))));
}

#[test]
fn preserves_unused_checked_operations_and_bounds_checks() {
    let optimized = optimize_required(source_mir(
        r"
        main :: proc(value: i32, index: u64, items: []i32) i32 {
            sum :: value + 1
            quotient :: value / 0
            shifted :: value bShl value
            narrowed :: @intCast(i8, value)
            element :: items[index]
            range :: items[index..]
            return 0
        }
    ",
    ));
    let values: Vec<_> = optimized.functions[0]
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match statement {
            Statement::Assign { value, .. } => Some(value),
            _ => None,
        })
        .collect();
    assert_eq!(
        values
            .iter()
            .filter(|value| matches!(value, Rvalue::Binary { .. }))
            .count(),
        3
    );
    assert!(
        values
            .iter()
            .any(|value| matches!(value, Rvalue::Cast { .. }))
    );
    assert!(
        values
            .iter()
            .any(|value| matches!(value, Rvalue::SliceIndex { .. }))
    );
    assert!(
        values
            .iter()
            .any(|value| matches!(value, Rvalue::SliceRange { .. }))
    );
}

#[test]
fn preserves_unused_volatile_loads() {
    let optimized = optimize_required(source_mir(
        r"
        main :: proc(pointer: ^i32) i32 {
            unused :: @volatileLoad(pointer)
            return 0
        }
    ",
    ));
    assert!(
        optimized.functions[0].blocks[0]
            .statements
            .iter()
            .any(|statement| matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::VolatileLoad { .. },
                    ..
                }
            ))
    );
}

#[test]
fn preserves_unused_protocol_calls_and_their_receiver() {
    let optimized = optimize_required(source_mir(
        r"
        Read :: protocol { read :: proc(self: ^Self) i32 }
        AnyRead :: @protocol(Read)
        main :: proc(reader: AnyRead) i32 {
            unused :: reader.read()
            return 0
        }
    ",
    ));
    assert!(
        optimized.functions[0].blocks[0]
            .statements
            .iter()
            .any(|statement| matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::ProtocolCall { .. },
                    ..
                }
            ))
    );
}

#[test]
fn unused_checked_results_still_report_runtime_errors_at_their_source() {
    for (ty, expression, value, message) in [
        ("i8", "value + 1", "127", "overflow"),
        ("i32", "value / 0", "1", "divide by zero"),
        ("i32", "value bShl value", "32", "shift count"),
        (
            "i32",
            "@intCast(i8, value)",
            "128",
            "@intCast value out of range",
        ),
    ] {
        let source = format!(
            "check :: proc(value: {ty}) i32 {{\n    unused :: {expression}\n    return 0\n}}\nmain :: proc() i32 {{ return check({value}) }}"
        );
        let mut mir = source_mir_at(&source, "unused.ysa");
        mir.source_path = Some("unused.ysa".into());
        for function in &mut mir.functions {
            function.source = Some(std::sync::Arc::new(ysa_diagnostics::SourceFile::new(
                "unused.ysa",
                &source,
            )));
        }
        let optimized = optimize_required(mir);
        let error = ysa_runtime::run_main(&optimized)
            .err()
            .unwrap_or_else(|| panic!("{expression} must fail"));
        assert!(
            error.render(None).contains(message),
            "{expression}: {error:?}"
        );
        assert_eq!(error.source_path.as_deref(), Some("unused.ysa"));
        let span = error.span.unwrap_or_else(|| panic!("missing error span"));
        let start = source
            .find(expression)
            .unwrap_or_else(|| panic!("missing expression"));
        assert!(
            span.start >= start && span.end <= start + expression.len() && span.start < span.end,
            "{span:?}: {expression}"
        );
    }
}
