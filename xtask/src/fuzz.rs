//! Deterministic front-end and malformed-MIR fuzz smoke commands.

pub(super) fn run_mir(args: Vec<String>) -> Result<(), String> {
    let (iterations, initial_seed) = parse_seeded_iterations(args, 10_000, 0x5953_4120_4d49_5221)?;
    let output = ysa_driver::compile_text(
        "<malformed-mir-seed>",
        "main :: proc() i32 { value : i32 = 1 return value }",
    )
    .map_err(|error| error.to_string())?;
    if !output.diagnostics.is_empty() {
        return Err(format!(
            "malformed-MIR seed source produced diagnostics: {:?}",
            output.diagnostics
        ));
    }
    let base = output
        .mir
        .ok_or_else(|| "malformed-MIR seed source produced no MIR".to_string())?;
    let mut state = initial_seed;
    for iteration in 0..iterations {
        let mut malformed = base.as_ref().clone();
        mutate_mir(&mut malformed, next_fuzz_value(&mut state))?;
        if ysa_mir::validate_mir(&malformed).is_ok() {
            return Err(format!(
                "malformed MIR mutation was accepted: seed={initial_seed} iteration={iteration}"
            ));
        }
        if ysa_midend::optimize(malformed.clone()).is_ok() {
            return Err(format!(
                "optimizer accepted malformed MIR: seed={initial_seed} iteration={iteration}"
            ));
        }
        if ysa_runtime::run_main(&malformed).is_ok() {
            return Err(format!(
                "interpreter accepted malformed MIR: seed={initial_seed} iteration={iteration}"
            ));
        }
        if ysa_backend_llvm::emit_llvm_ir(&malformed, &ysa_backend_llvm::CodegenOptions::default())
            .is_ok()
        {
            return Err(format!(
                "LLVM backend accepted malformed MIR: seed={initial_seed} iteration={iteration}"
            ));
        }
    }
    println!("malformed MIR fuzz: {iterations} mutations passed with seed {initial_seed}");
    Ok(())
}

pub(super) fn run_front_end(args: Vec<String>) -> Result<(), String> {
    let (iterations, mut seed) = parse_seeded_iterations(args, 10_000, 0x5953_4120_4655_5a5a)?;
    let initial_seed = seed;
    for iteration in 0..iterations {
        let source = fuzz_source(&mut seed);
        let path = format!("<fuzz seed={initial_seed} iteration={iteration}>");
        let _output = ysa_driver::compile_text(path, source).map_err(|error| error.to_string())?;
    }
    println!("front-end fuzz: {iterations} inputs passed with seed {initial_seed}");
    Ok(())
}

fn parse_seeded_iterations(
    args: Vec<String>,
    default_iterations: u64,
    default_seed: u64,
) -> Result<(u64, u64), String> {
    let mut iterations = default_iterations;
    let mut seed = default_seed;
    let mut iter = args.into_iter();
    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "--iterations" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--iterations`".to_string())?;
                iterations = value
                    .parse()
                    .map_err(|error| format!("invalid iteration count `{value}`: {error}"))?;
            }
            "--seed" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "missing value after `--seed`".to_string())?;
                seed = value
                    .parse()
                    .map_err(|error| format!("invalid fuzz seed `{value}`: {error}"))?;
            }
            other => return Err(format!("unknown fuzz option `{other}`")),
        }
    }
    if iterations == 0 {
        return Err("iteration count must be greater than zero".to_string());
    }
    Ok((iterations, seed))
}

fn mutate_mir(module: &mut ysa_mir::MirModule, entropy: u64) -> Result<(), String> {
    use ysa_mir::{
        BasicBlockId, LocalId, Operand, Place, PlaceProjections, SourceInfo, Statement, Terminator,
    };

    let function = module
        .functions
        .first_mut()
        .ok_or_else(|| "malformed-MIR seed has no function".to_string())?;
    let block = function
        .blocks
        .first_mut()
        .ok_or_else(|| "malformed-MIR seed function has no block".to_string())?;
    let source = block.statements.first().map_or(
        SourceInfo {
            span: ysa_diagnostics::Span::new(0, 0),
        },
        |statement| match statement {
            Statement::Asm { source, .. }
            | Statement::Assign { source, .. }
            | Statement::Eval { source, .. } => *source,
        },
    );
    match entropy % 10 {
        0 => function.param_count = usize::MAX,
        1 => block.id = BasicBlockId(u32::MAX),
        2 => {
            block.terminator = Terminator::Goto {
                target: BasicBlockId(u32::MAX),
            };
        }
        3 => {
            block.terminator = Terminator::Return {
                source: Some(source),
                value: None,
            };
        }
        4 => {
            block.terminator = Terminator::Return {
                source: Some(source),
                value: Some(Operand::Copy(Place {
                    local: LocalId(u32::MAX),
                    projections: PlaceProjections::new(),
                })),
            };
        }
        mutation => mutate_first_statement(block, source, mutation)?,
    }
    Ok(())
}

fn mutate_first_statement(
    block: &mut ysa_mir::BasicBlock,
    source: ysa_mir::SourceInfo,
    mutation: u64,
) -> Result<(), String> {
    use ysa_mir::{
        CallAbi, CallTarget, Constant, FunctionId, LocalId, Operand, Place, PlaceProjections,
        Projection, Rvalue, Statement,
    };
    use ysa_sema::Type;

    let statement = block
        .statements
        .first_mut()
        .ok_or_else(|| "malformed-MIR seed block has no statement".to_string())?;
    let Statement::Assign { target, value, .. } = statement else {
        return Err("malformed-MIR seed statement is not an assignment".to_string());
    };
    *value = match mutation {
        5 => {
            target.projections.push(Projection::Deref);
            return Ok(());
        }
        6 => Rvalue::Use {
            source,
            ty: Type::Bool,
            operand: Operand::Const(Constant::Bool(true)),
        },
        7 => Rvalue::SliceIndex {
            source,
            element_ty: Type::I32,
            slice: Operand::Const(Constant::Int(1)),
            index: Operand::Const(Constant::Int(0)),
        },
        8 => Rvalue::Call {
            params: std::sync::Arc::from([]),
            source,
            ty: Type::I32,
            callee: CallTarget::Function(FunctionId(u32::MAX)),
            abi: CallAbi::Ysa,
            safepoint: false,
            args: Box::default(),
        },
        _ => Rvalue::Use {
            source,
            ty: Type::I32,
            operand: Operand::Copy(Place {
                local: LocalId(u32::MAX),
                projections: PlaceProjections::new(),
            }),
        },
    };
    Ok(())
}

fn fuzz_source(state: &mut u64) -> String {
    const TOKENS: &[&str] = &[
        "main",
        "proc",
        "struct",
        "tag",
        "error",
        "protocol",
        "match",
        "while",
        "for",
        "return",
        "break",
        "continue",
        "defer",
        "give",
        "try",
        "catch",
        "orelse",
        "and",
        "or",
        "not",
        "mut",
        "i32",
        "u8",
        "bool",
        "void",
        "@import",
        "@alloc",
        "::",
        ":=",
        ":",
        "=",
        "!",
        "?",
        "^",
        "[]",
        "[*]",
        ".",
        "..",
        "..=",
        "+",
        "-",
        "*",
        "/",
        "%",
        "==",
        "!=",
        "<",
        ">",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        ",",
        "\n",
        "\"x\"",
        "0",
        "1",
        "255",
        "_",
        ";comment\n",
    ];
    let token_count = fuzz_index(next_fuzz_value(state), 96);
    let mut source = String::new();
    for _ in 0..token_count {
        let index = fuzz_index(next_fuzz_value(state), TOKENS.len());
        source.push_str(TOKENS[index]);
        if next_fuzz_value(state).is_multiple_of(4) {
            source.push('\n');
        } else {
            source.push(' ');
        }
    }
    source
}

fn fuzz_index(value: u64, upper_bound: usize) -> usize {
    let upper_bound = u64::try_from(upper_bound).unwrap_or_else(|_| {
        panic!("fuzz token table length does not fit the deterministic RNG width")
    });
    usize::try_from(value % upper_bound)
        .unwrap_or_else(|_| panic!("bounded fuzz index does not fit the host pointer width"))
}

fn next_fuzz_value(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}
