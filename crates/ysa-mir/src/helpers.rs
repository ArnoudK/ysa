use super::*;
pub(super) fn collect_gc_enabled_procs<'a>(
    modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> HashMap<String, bool> {
    let procs = modules
        .into_iter()
        .flat_map(|module| module.decls.iter())
        .filter_map(|decl| match decl {
            ysa_sema::Decl::Proc(proc) => Some(proc),
            _ => None,
        })
        .collect::<Vec<_>>();

    let mut gc_enabled = procs
        .iter()
        .map(|proc| (proc.canonical_path.mangle(), proc_uses_gc_directly(proc)))
        .collect::<HashMap<_, _>>();

    let mut changed = true;
    while changed {
        changed = false;
        for proc in &procs {
            let canonical_name = proc.canonical_path.mangle();
            if gc_enabled.get(&canonical_name).copied().unwrap_or(false) {
                continue;
            }
            if block_calls_gc_enabled(&proc.body, &gc_enabled) {
                gc_enabled.insert(canonical_name, true);
                changed = true;
            }
        }
    }

    gc_enabled
}

pub(super) fn collect_proc_param_types<'a>(
    modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> HashMap<String, Vec<(ysa_sema::ParamMode, Type)>> {
    modules
        .into_iter()
        .flat_map(|module| module.decls.iter())
        .filter_map(|decl| match decl {
            ysa_sema::Decl::Proc(proc) if proc_is_runtime_lowerable(proc) => Some(proc),
            _ => None,
        })
        .map(|proc| {
            (
                proc.canonical_path.mangle(),
                proc.params
                    .iter()
                    .map(|param| (param.mode, param.binding.ty.clone()))
                    .collect(),
            )
        })
        .collect()
}

pub(super) fn proc_uses_gc_directly(proc: &ysa_sema::ProcDecl) -> bool {
    proc.params
        .iter()
        .any(|param| param.binding.ty.uses_gc_managed_refs())
        || proc.return_type.uses_gc_managed_refs()
        || block_uses_gc_directly(&proc.body)
}

pub(super) fn block_uses_gc_directly(block: &Block) -> bool {
    block.statements.iter().any(stmt_uses_gc_directly)
}

pub(super) fn stmt_uses_gc_directly(statement: &Stmt) -> bool {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            expr_uses_gc_directly(value)
        }
        Stmt::Match { value, arms, .. } => {
            expr_uses_gc_directly(value)
                || arms.iter().any(|arm| block_uses_gc_directly(&arm.block))
        }
        Stmt::For(statement) => match &statement.source {
            ForSource::Slice { value, .. } => {
                expr_uses_gc_directly(value) || block_uses_gc_directly(&statement.body)
            }
            ForSource::Range { start, end, .. } => {
                expr_uses_gc_directly(start)
                    || expr_uses_gc_directly(end)
                    || block_uses_gc_directly(&statement.body)
            }
        },
        Stmt::While(statement) => {
            expr_uses_gc_directly(&statement.condition) || block_uses_gc_directly(&statement.body)
        }
        Stmt::Defer(block) => block_uses_gc_directly(block),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr_uses_gc_directly),
        Stmt::Expr(expr) => expr_uses_gc_directly(expr),
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
    }
}

pub(super) fn block_calls_gc_enabled(block: &Block, gc_enabled: &HashMap<String, bool>) -> bool {
    block
        .statements
        .iter()
        .any(|statement| stmt_calls_gc_enabled(statement, gc_enabled))
}

pub(super) fn stmt_calls_gc_enabled(statement: &Stmt, gc_enabled: &HashMap<String, bool>) -> bool {
    match statement {
        Stmt::Bind { value, .. } | Stmt::Assign { value, .. } | Stmt::Give { value, .. } => {
            expr_calls_gc_enabled(value, gc_enabled)
        }
        Stmt::Match { value, arms, .. } => {
            expr_calls_gc_enabled(value, gc_enabled)
                || arms
                    .iter()
                    .any(|arm| block_calls_gc_enabled(&arm.block, gc_enabled))
        }
        Stmt::For(statement) => match &statement.source {
            ForSource::Slice { value, .. } => {
                expr_calls_gc_enabled(value, gc_enabled)
                    || block_calls_gc_enabled(&statement.body, gc_enabled)
            }
            ForSource::Range { start, end, .. } => {
                expr_calls_gc_enabled(start, gc_enabled)
                    || expr_calls_gc_enabled(end, gc_enabled)
                    || block_calls_gc_enabled(&statement.body, gc_enabled)
            }
        },
        Stmt::While(statement) => {
            expr_calls_gc_enabled(&statement.condition, gc_enabled)
                || block_calls_gc_enabled(&statement.body, gc_enabled)
        }
        Stmt::Defer(block) => block_calls_gc_enabled(block, gc_enabled),
        Stmt::Return { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_calls_gc_enabled(value, gc_enabled)),
        Stmt::Expr(expr) => expr_calls_gc_enabled(expr, gc_enabled),
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
    }
}

pub(super) fn expr_uses_gc_directly(expr: &Expr) -> bool {
    if expr.ty.uses_gc_managed_refs() {
        return true;
    }
    match &expr.kind {
        ExprKind::Call(callee, args) => {
            builtin_call_uses_gc_directly(callee, args)
                || expr_uses_gc_directly(callee)
                || args.iter().any(expr_uses_gc_directly)
        }
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner) => expr_uses_gc_directly(inner),
        ExprKind::Field(base, _) => expr_uses_gc_directly(base),
        ExprKind::SliceIndex(base, index) => {
            expr_uses_gc_directly(base) || expr_uses_gc_directly(index)
        }
        ExprKind::SliceRange { base, start, end } => {
            expr_uses_gc_directly(base)
                || expr_uses_gc_directly(start)
                || end.as_ref().is_some_and(|end| expr_uses_gc_directly(end))
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            expr_uses_gc_directly(lhs) || expr_uses_gc_directly(rhs)
        }
        ExprKind::Catch { expr, block, .. } => {
            expr_uses_gc_directly(expr) || block_uses_gc_directly(block)
        }
        ExprKind::StructValueLiteral(fields) => fields
            .iter()
            .any(|field| expr_uses_gc_directly(&field.value)),
        ExprKind::ArrayValueLiteral(values) => values.iter().any(expr_uses_gc_directly),
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_uses_gc_directly(value)),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => false,
    }
}

pub(super) fn expr_calls_gc_enabled(expr: &Expr, gc_enabled: &HashMap<String, bool>) -> bool {
    match &expr.kind {
        ExprKind::Call(callee, args) => {
            if let Some(canonical_name) = callee
                .resolved_to
                .as_ref()
                .and_then(|resolved| resolved.canonical_path.as_ref())
                .map(|path| path.mangle())
                && gc_enabled.get(&canonical_name).copied().unwrap_or(false)
            {
                return true;
            }
            expr_calls_gc_enabled(callee, gc_enabled)
                || args
                    .iter()
                    .any(|arg| expr_calls_gc_enabled(arg, gc_enabled))
        }
        ExprKind::AddressOf(inner)
        | ExprKind::Not(inner)
        | ExprKind::Deref(inner)
        | ExprKind::Try(inner)
        | ExprKind::OptionSome(inner)
        | ExprKind::ErrorUnionOk(inner)
        | ExprKind::ErrorUnionErr(inner) => expr_calls_gc_enabled(inner, gc_enabled),
        ExprKind::Field(base, _) => expr_calls_gc_enabled(base, gc_enabled),
        ExprKind::SliceIndex(base, index) => {
            expr_calls_gc_enabled(base, gc_enabled) || expr_calls_gc_enabled(index, gc_enabled)
        }
        ExprKind::SliceRange { base, start, end } => {
            expr_calls_gc_enabled(base, gc_enabled)
                || expr_calls_gc_enabled(start, gc_enabled)
                || end
                    .as_ref()
                    .is_some_and(|end| expr_calls_gc_enabled(end, gc_enabled))
        }
        ExprKind::OrElse(lhs, rhs)
        | ExprKind::Binary(lhs, _, rhs)
        | ExprKind::Compare(lhs, _, rhs) => {
            expr_calls_gc_enabled(lhs, gc_enabled) || expr_calls_gc_enabled(rhs, gc_enabled)
        }
        ExprKind::Catch { expr, block, .. } => {
            expr_calls_gc_enabled(expr, gc_enabled) || block_calls_gc_enabled(block, gc_enabled)
        }
        ExprKind::StructValueLiteral(fields) => fields
            .iter()
            .any(|field| expr_calls_gc_enabled(&field.value, gc_enabled)),
        ExprKind::ArrayValueLiteral(values) => values
            .iter()
            .any(|value| expr_calls_gc_enabled(value, gc_enabled)),
        ExprKind::TagValueLiteral { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_calls_gc_enabled(value, gc_enabled)),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::StructTypeLiteral(_)
        | ExprKind::OptionNone
        | ExprKind::Name(_)
        | ExprKind::InferredMember(_)
        | ExprKind::Builtin(_) => false,
    }
}

pub(super) fn builtin_call_uses_gc_directly(callee: &Expr, args: &[Expr]) -> bool {
    let ExprKind::Builtin(name) = &callee.kind else {
        return false;
    };
    match name.as_str() {
        "withGC" => true,
        "createGC" => true,
        "allocator" | "collect" => true,
        "create" | "alloc" | "realloc" => args
            .first()
            .and_then(|allocator| allocator.const_value.as_ref())
            .is_some_and(|value| matches!(value, ysa_sema::Value::Allocator(AllocatorKind::Gc))),
        _ => false,
    }
}

pub(super) fn lower_match_pattern(
    pattern: &MatchPattern,
    value_ty: &Type,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> Option<Constant> {
    match pattern {
        MatchPattern::Wildcard(_) => None,
        MatchPattern::Int(value, _) => Some(Constant::Int(*value)),
        MatchPattern::Bool(value, _) => Some(Constant::Bool(*value)),
        MatchPattern::String(value, _) => Some(Constant::String(value.clone())),
        MatchPattern::TagVariant { name, .. } => {
            if let Type::ErrorUnion { .. } = value_ty {
                return match name.as_str() {
                    "err" => Some(Constant::Bool(false)),
                    "ok" => Some(Constant::Bool(true)),
                    _ => None,
                };
            }
            if !type_is_tag(value_ty, struct_info) {
                return None;
            }
            Some(Constant::Int(i64::from(tag_variant_index_from_type(
                value_ty,
                name,
                struct_info,
            ))))
        }
        MatchPattern::OptionNone(_) => Some(Constant::Bool(false)),
        MatchPattern::OptionSome { .. } => Some(Constant::Bool(true)),
    }
}

pub(super) fn value_source_span(value: &Rvalue) -> Span {
    match value {
        Rvalue::Use { source, .. }
        | Rvalue::Binary { source, .. }
        | Rvalue::Compare { source, .. }
        | Rvalue::AggregateStruct { source, .. }
        | Rvalue::Variant { source, .. }
        | Rvalue::AddressOf { source, .. }
        | Rvalue::Cast { source, .. }
        | Rvalue::Not { source, .. }
        | Rvalue::GcEnable { source }
        | Rvalue::InitGc { source }
        | Rvalue::GcAllocator { source, .. }
        | Rvalue::Alloc { source, .. }
        | Rvalue::Collect { source, .. }
        | Rvalue::Realloc { source, .. }
        | Rvalue::Free { source, .. }
        | Rvalue::SliceIndex { source, .. }
        | Rvalue::SliceRange { source, .. }
        | Rvalue::MemCopy { source, .. }
        | Rvalue::MemSet { source, .. }
        | Rvalue::Call { source, .. }
        | Rvalue::CallPtr { source, .. } => source.span,
    }
}

pub(super) fn builtin_element_type_at(args: &[Expr], index: usize, builtin_name: &str) -> Type {
    match args.get(index).and_then(|arg| arg.const_value.as_ref()) {
        Some(ysa_sema::Value::Type(ty)) => ty.clone(),
        _ => panic!("builtin `@{builtin_name}` missing type argument during MIR lowering"),
    }
}

pub(super) fn exhaustive_bool_switch_default(
    arms: &[(Constant, BasicBlockId)],
) -> Option<BasicBlockId> {
    let mut true_target = None;
    let mut false_target = None;
    for (constant, target) in arms {
        match constant {
            Constant::Bool(true) => true_target = Some(*target),
            Constant::Bool(false) => false_target = Some(*target),
            Constant::Int(_)
            | Constant::F32(_)
            | Constant::F64(_)
            | Constant::String(_)
            | Constant::Allocator(_)
            | Constant::Null(_)
            | Constant::ProcRef { .. } => return None,
        }
    }
    true_target
        .or(false_target)
        .filter(|_| true_target.is_some() && false_target.is_some())
}

pub(super) fn expr_can_lower_to_operand(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Bool(_)
            | ExprKind::String(_)
            | ExprKind::Name(_)
            | ExprKind::InferredMember(_)
            | ExprKind::Deref(_)
            | ExprKind::Field(_, _)
    )
}

#[cfg(test)]
mod tests {
    use ysa_diagnostics::Span;
    use ysa_sema::{ModuleKey, Stmt, Type, analyze, analyze_with_module_key};
    use ysa_syntax::parse;

    use super::{
        CompareOp, Constant, Operand, Place, Projection, Rvalue, Statement, Terminator,
        lower_to_mir,
    };

    #[test]
    fn lower_to_mir_preserves_source_path_and_binary_span() {
        let source = "main :: proc() i32 {\n    value := 1 + 2\n    return value\n}\n";
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(mir.source_path.as_deref(), Some("<memory>"));
        let statement = &mir.functions[0].blocks[0].statements[0];
        let Statement::Assign { value, .. } = statement else {
            panic!("expected assign");
        };
        let Rvalue::Binary { source, .. } = value else {
            panic!("expected binary");
        };
        assert_ne!(source.span, Span::new(0, 0));

        let Stmt::Bind { value: expr, .. } = &analysis
            .module
            .decls
            .iter()
            .find_map(|decl| {
                if let ysa_sema::Decl::Proc(proc) = decl {
                    proc.body.statements.first()
                } else {
                    None
                }
            })
            .expect("expected stmt")
        else {
            panic!("expected bind");
        };
        assert_eq!(source.span, expr.span);
    }

    #[test]
    fn lowers_struct_field_accesses_to_projected_places() {
        let source = r#"
            Vec2 :: struct {
                x : i64,
                y : i64,
            }

            main :: proc(input: mut Vec2) i64 {
                point : Vec2 = input
                value :: point.x
                point.x = value
                return value
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[1] else {
            panic!("expected value binding assignment");
        };
        let Rvalue::Use {
            operand: Operand::Copy(place),
            ..
        } = value
        else {
            panic!("expected projected copy operand");
        };
        assert_eq!(place.projections, vec![Projection::Field(0)]);

        let Statement::Assign { target, .. } = &block.statements[2] else {
            panic!("expected field assignment");
        };
        assert_eq!(target.projections, vec![Projection::Field(0)]);
    }

    #[test]
    fn lowers_typed_struct_value_literals_to_aggregate_rvalues() {
        let source = r#"
            Vec2 :: struct {
                x : i32,
                y : i32,
            }

            main :: proc() i32 {
                point : Vec2 : Vec2.{
                    y: 2,
                    x: 1,
                }
                return point.y
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected point binding assignment");
        };
        let Rvalue::AggregateStruct { fields, .. } = value else {
            panic!("expected aggregate struct rvalue");
        };
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0], Operand::Const(super::Constant::Int(1)));
        assert_eq!(fields[1], Operand::Const(super::Constant::Int(2)));
    }

    #[test]
    fn lowers_match_statements_to_switch_terminators() {
        let source = r#"
            main :: proc(value: bool) i32 {
                match value {
                    true => {
                        return 1
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(mir.functions[0].blocks.len(), 3);
        let Terminator::Switch {
            discr,
            arms,
            otherwise,
            ..
        } = &mir.functions[0].blocks[0].terminator
        else {
            panic!("expected switch terminator");
        };
        assert!(matches!(discr, Operand::Copy(_)));
        assert_eq!(arms.len(), 1);
        assert_eq!(arms[0].0, super::Constant::Bool(true));
        assert_eq!(otherwise, &Some(super::BasicBlockId(2)));
    }

    #[test]
    fn does_not_emit_join_block_when_all_match_arms_return() {
        let source = r#"
            main :: proc() i32 {
                value :: "yes"
                match value {
                    "yes" => {
                        return 7
                    }
                    _ => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert_eq!(mir.functions[0].blocks.len(), 3);
        assert!(
            mir.functions[0]
                .blocks
                .iter()
                .all(|block| !matches!(block.terminator, Terminator::Return { value: None, .. }))
        );
    }

    #[test]
    fn lowers_direct_proc_calls() {
        let source = r#"
            add_one :: proc(value: i32) i32 {
                return value + 1
            }

            main :: proc() i32 {
                result : i32 : add_one(4)
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[1].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected call assignment");
        };
        let Rvalue::Call {
            callee,
            abi,
            safepoint,
            args,
            ..
        } = value
        else {
            panic!("expected call rvalue");
        };
        assert_eq!(callee, "<memory>::add_one");
        assert_eq!(*abi, crate::CallAbi::Ysa);
        assert!(!safepoint);
        assert_eq!(args, &vec![Operand::Const(super::Constant::Int(4))]);
    }

    #[test]
    fn lowers_extern_proc_calls_to_symbol_name() {
        let source = r#"
            abs :: @extern(.c, "abs", proc(value: i32) i32)

            main :: proc() i32 {
                result : i32 : abs(-7)
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[0].blocks[0];

        let Statement::Assign { value, .. } = &block.statements[0] else {
            panic!("expected call assignment");
        };
        let Rvalue::Call {
            callee,
            abi,
            safepoint,
            args,
            ..
        } = value
        else {
            panic!("expected call rvalue");
        };
        assert_eq!(callee, "abs");
        assert_eq!(*abi, crate::CallAbi::NativeC);
        assert!(!safepoint);
        assert_eq!(args, &vec![Operand::Const(super::Constant::Int(-7))]);
    }

    #[test]
    fn marks_calls_to_gc_enabled_callees_as_safepoints() {
        let source = r#"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                @withGC()
                result : i32 : bump()
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(*safepoint);
    }

    #[test]
    fn marks_gc_enabled_callees_as_safepoints_without_local_with_gc() {
        let source = r#"
            bump :: proc() i32 {
                @withGC()
                return 1
            }

            main :: proc() i32 {
                result : i32 : bump()
                return result
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let block = &mir.functions[1].blocks[0];

        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(*safepoint);
    }

    #[test]
    fn infers_gc_enabled_callees_from_gc_alloc_without_with_gc() {
        let source = r#"
            make_value :: proc() ^mut i32 {
                value := @createGC().allocator().create(i32)
                return value
            }

            main :: proc() ^mut i32 {
                return make_value()
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);

        assert!(mir.functions[0].gc_enabled);
        let block = &mir.functions[1].blocks[0];
        let Some(Statement::Assign { value, .. }) = block
            .statements
            .iter()
            .find(|statement| matches!(statement, Statement::Assign { .. }))
        else {
            panic!("expected call assignment");
        };
        let Rvalue::Call { safepoint, .. } = value else {
            panic!("expected call rvalue");
        };
        assert!(*safepoint);
    }

    #[test]
    fn lowers_for_range_to_counted_cfg() {
        let source = r#"
            main :: proc() i64 {
                sum : i64 = 0
                for 0..<5 |index| {
                    sum = sum + index
                }
                return sum
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert_eq!(function.blocks.len(), 5);
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare {
                            op: CompareOp::Lt,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_for_slice_to_index_and_element_access() {
        let source = r#"
            main :: proc(args: []string) u64 {
                count : u64 = 0
                for args |index, item| {
                    count = index + 1
                }
                return count
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert_eq!(function.blocks.len(), 5);
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::SliceIndex { .. },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_inclusive_for_range_without_unconditional_terminal_increment() {
        let source = r#"
            main :: proc() u8 {
                start : u8 = 255
                seen : bool = false
                for start..=start |value| {
                    seen = true
                }
                match seen {
                    true => {
                        return 0
                    }
                    _ => {
                        return 1
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    otherwise: Some(_),
                    ..
                }
            ) && block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Compare {
                            op: CompareOp::Lt,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_while_to_loop_cfg() {
        let source = r#"
            main :: proc() i32 {
                count : i32 = 0
                keep_going : bool = true
                while keep_going {
                    count = count + 1
                    keep_going = false
                }
                return count
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.len() >= 4);
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.len() == 1 && arms[0].0 == Constant::Bool(true)
            )
        }));
    }

    #[test]
    fn lowers_option_match_to_tag_switch_and_payload_binding() {
        let source = r#"
            Node :: struct {
                value : i32,
                next : ?^Node,
            }

            main :: proc() i32 {
                tail : Node = Node.{
                    value: 32,
                    next: None,
                }
                head : Node = Node.{
                    value: 10,
                    next: Some(^tail),
                }
                match head.next {
                    Some(node) => {
                        return node^.value
                    }
                    None => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(true))
                    && arms.iter().any(|(constant, _)| *constant == Constant::Bool(false))
            )
        }));
        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Use {
                            operand: Operand::Copy(Place {
                                projections,
                                ..
                            }),
                            ..
                        },
                        ..
                    } if projections.last() == Some(&Projection::Field(1))
                )
            })
        }));
    }

    #[test]
    fn lowers_tag_constructor_and_match() {
        let source = r#"
            MyTag :: tag {
                num : i32,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.num{7}
                match value {
                    .num |item| => {
                        return item
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(matches!(
            function.blocks[0].statements[0],
            Statement::Assign {
                value: Rvalue::Variant {
                    variant_index: 0,
                    ..
                },
                ..
            }
        ));
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Int(0))
                    && arms.iter().any(|(constant, _)| *constant == Constant::Int(1))
            )
        }));
    }

    #[test]
    fn lowers_tag_constructor_with_struct_payload() {
        let source = r#"
            Pair :: struct {
                left : i32,
                right : i32,
            }

            MyTag :: tag {
                pair : Pair,
                flag : bool,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.pair{Pair.{
                    left: 10,
                    right: 32,
                }}
                match value {
                    .pair |item| => {
                        return item.right
                    }
                    .flag |_| => {
                        return 0
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Variant {
                            variant_index: 0,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_empty_tag_variant() {
        let source = r#"
            MyTag :: tag {
                empty : void,
                int : i32,
            }

            main :: proc() i32 {
                value : MyTag = MyTag.empty{}
                match value {
                    .empty => {
                        return 0
                    }
                    .int |item| => {
                        return item
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];

        assert!(function.blocks.iter().any(|block| {
            block.statements.iter().any(|statement| {
                matches!(
                    statement,
                    Statement::Assign {
                        value: Rvalue::Variant {
                            variant_index: 0,
                            payload: None,
                            ..
                        },
                        ..
                    }
                )
            })
        }));
    }

    #[test]
    fn lowers_error_union_match_binding() {
        let source = r#"
            MyError :: error {
                not_found,
            }

            parse :: proc(flag: bool) MyError!i32 {
                match flag {
                    true => {
                        return 7
                    }
                    false => {
                        return MyError.not_found
                    }
                }
            }

            main :: proc() i32 {
                result : MyError!i32 = parse(false)
                match result {
                    .err |err| => {
                        match err {
                            .not_found => {
                                return 42
                            }
                        }
                    }
                    .ok |value| => {
                        return value
                    }
                }
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[1];

        assert!(function.locals.iter().any(|local| local.name == "err"));
        assert!(function.blocks.iter().any(|block| {
            matches!(
                block.terminator,
                Terminator::Switch {
                    ref arms,
                    otherwise: Some(_),
                    ..
                } if arms.iter().any(|(constant, _)| *constant == Constant::Bool(false))
                    && arms.iter().any(|(constant, _)| *constant == Constant::Bool(true))
            )
        }));
    }

    #[test]
    fn widens_large_tag_discriminants() {
        let mut source = String::from("Big :: tag {\n");
        for index in 0..260 {
            source.push_str(&format!("    v{index} : void,\n"));
        }
        source.push_str("}\n");

        let parsed = parse(&source);
        let analysis = analyze(&parsed.module);
        let mir = lower_to_mir(&analysis.module);
        let big = mir
            .structs
            .values()
            .find(|shape| shape.name == "Big")
            .expect("Big shape");
        assert_eq!(big.field_types[0], Type::U16);
    }

    #[test]
    fn lowers_generated_struct_methods_with_anonymous_struct_members() {
        let source = r#"
            ArrayList :: comptime proc(T: type) type {
                return struct {
                    size : u64,
                    items : [](.c_alloc)mut T,
                    set_first :: proc(self: ^mut ArrayList(T), value: T) void {
                        self^.items[0] = value
                    }
                    first :: proc(self: ArrayList(T)) T {
                        return self.items[0]
                    }
                }
            }

            main :: proc(list: ArrayList(i32)) i32 {
                return list.first()
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze_with_module_key(
            &parsed.module,
            ModuleKey::SourcePath("src/main.ysa".to_string()),
        );
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let _mir = lower_to_mir(&analysis.module);
    }

    #[test]
    fn lowers_slice_index_expressions_to_slice_index_rvalues() {
        let source = r#"
            main :: proc(items: []i32) i32 {
                value :: items[0]
                return value
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::SliceIndex { .. },
                    ..
                }
            )
        }));
    }

    #[test]
    fn lowers_slice_index_assignment_targets_to_index_projections() {
        let source = r#"
            main :: proc(items: []mut i32) void {
                items[0] = 7
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    target: Place { projections, .. },
                    ..
                } if matches!(projections.as_slice(), [Projection::Index(_)])
            )
        }));
    }

    #[test]
    fn lowers_address_of_slice_index_places_to_index_projections() {
        let source = r#"
            main :: proc(items: []mut i32) ^mut i32 {
                return ^items[0]
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::AddressOf {
                        place: Place { projections, .. },
                        ..
                    },
                    ..
                } if matches!(projections.as_slice(), [Projection::Index(_)])
            )
        }));
    }

    #[test]
    fn lowers_logical_not_rvalues() {
        let source = r#"
            main :: proc() bool {
                value :: not false
                return value
            }
        "#;
        let parsed = parse(source);
        let analysis = analyze(&parsed.module);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let mir = lower_to_mir(&analysis.module);
        let function = &mir.functions[0];
        assert!(function.blocks[0].statements.iter().any(|statement| {
            matches!(
                statement,
                Statement::Assign {
                    value: Rvalue::Not { .. },
                    ..
                }
            )
        }));
    }
}

pub(super) fn lower_simple_operand_with_hint(
    expr: &Expr,
    expected_ty: Option<&Type>,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    local_ids: &HashMap<String, LocalId>,
    locals: &[Local],
) -> Operand {
    if let Some(constant) = constant_from_expr_with_hint(expr, expected_ty) {
        return Operand::Const(constant);
    }

    match &expr.kind {
        ExprKind::Int(value) => Operand::Const(Constant::Int(*value)),
        ExprKind::Float(bits) => match contextual_operand_type(expr, expected_ty) {
            Type::F32 => Operand::Const(Constant::F32((f64::from_bits(*bits) as f32).to_bits())),
            Type::F64 => Operand::Const(Constant::F64(*bits)),
            _ => panic!("TODO: MIR float literal must be contextualized before lowering"),
        },
        ExprKind::Bool(value) => Operand::Const(Constant::Bool(*value)),
        ExprKind::String(value) => Operand::Const(Constant::String(value.clone())),
        ExprKind::StructTypeLiteral(_) => {
            unreachable!("compile-time-only struct type literals must not lower into MIR")
        }
        ExprKind::StructValueLiteral(_) => {
            panic!("TODO: MIR struct value literals must lower through Rvalue::AggregateStruct")
        }
        ExprKind::ArrayValueLiteral(_) => {
            panic!("TODO: MIR array value literals must lower through Rvalue::AggregateStruct")
        }
        ExprKind::TagValueLiteral { .. } => {
            panic!("TODO: MIR tag value literals must lower through Rvalue::Variant")
        }
        ExprKind::OptionNone => {
            panic!("TODO: MIR option none operands must lower through Rvalue::Variant")
        }
        ExprKind::OptionSome(_) => {
            panic!("TODO: MIR option some operands must lower through Rvalue::Variant")
        }
        ExprKind::ErrorUnionErr(_) | ExprKind::ErrorUnionOk(_) => {
            panic!("TODO: MIR error unions must lower through Rvalue::Variant")
        }
        ExprKind::Try(_) | ExprKind::OrElse(_, _) | ExprKind::Catch { .. } => {
            panic!("TODO: MIR try/orelse/catch must lower through control-flow operand lowering")
        }
        ExprKind::Name(name) => Operand::Copy(Place {
            local: *local_ids
                .get(name)
                .unwrap_or_else(|| panic!("TODO: MIR local `{name}` not found")),
            projections: Vec::new(),
        }),
        ExprKind::InferredMember(name) => {
            unreachable!("compile-time-only inferred member `.{name}` must not lower into MIR")
        }
        ExprKind::Builtin(name) => {
            unreachable!("compile-time-only builtin `@{name}` must not lower into MIR")
        }
        ExprKind::AddressOf(_) => {
            panic!("TODO: MIR address-of operands must lower through Rvalue::AddressOf")
        }
        ExprKind::Not(_) => {
            panic!("TODO: MIR logical not operands must lower through Rvalue::Not")
        }
        ExprKind::SliceIndex(_, _) => {
            panic!("TODO: MIR slice index operands must lower through Rvalue::SliceIndex")
        }
        ExprKind::SliceRange { .. } => {
            panic!("TODO: MIR slice range operands must lower through Rvalue::SliceRange")
        }
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            place.projections.push(Projection::Deref);
            Operand::Copy(place)
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            let index = field_projection_index(&base.ty, field, struct_info);
            place.projections.push(Projection::Field(index));
            Operand::Copy(place)
        }
        ExprKind::Call(_, _) => {
            panic!("TODO: MIR call operands must lower through Rvalue::Call")
        }
        ExprKind::Binary(_, _, _) => {
            panic!("TODO: MIR binary operands must lower through Rvalue::Binary")
        }
        ExprKind::Compare(_, _, _) => {
            panic!("TODO: MIR compare operands must lower through Rvalue::Compare")
        }
    }
}

pub(super) fn contextual_operand_type(expr: &Expr, expected_ty: Option<&Type>) -> Type {
    match (&expr.ty, expected_ty) {
        (Type::ConstFloat, Some(Type::F32)) => Type::F32,
        (Type::ConstFloat, Some(Type::F64)) => Type::F64,
        _ => expr.ty.clone(),
    }
}

pub(super) fn lower_compare_op(op: SemaCompareOp) -> CompareOp {
    match op {
        SemaCompareOp::Lt => CompareOp::Lt,
        SemaCompareOp::Le => CompareOp::Le,
        SemaCompareOp::Eq => CompareOp::Eq,
        SemaCompareOp::FloatLt => CompareOp::FloatLt,
        SemaCompareOp::FloatLe => CompareOp::FloatLe,
        SemaCompareOp::FloatEq => CompareOp::FloatEq,
    }
}

pub(super) fn compare_operand_type(lhs: &Expr, rhs: &Expr) -> Type {
    if lhs.ty == Type::ConstInt && rhs.ty == Type::ConstInt {
        Type::ConstInt
    } else if lhs.ty == Type::ConstFloat && rhs.ty == Type::ConstFloat {
        Type::F64
    } else if lhs.ty == Type::ConstInt || lhs.ty == Type::ConstFloat {
        rhs.ty.clone()
    } else {
        lhs.ty.clone()
    }
}

pub(super) fn constant_from_expr(expr: &Expr) -> Option<Constant> {
    constant_from_expr_with_hint(expr, None)
}

pub(super) fn constant_from_expr_with_hint(
    expr: &Expr,
    expected_ty: Option<&Type>,
) -> Option<Constant> {
    if matches!(
        expr.resolved_to.as_ref().map(|resolved| &resolved.kind),
        Some(ysa_sema::ResolvedKind::Local)
    ) && !matches!(expr.const_value, Some(ysa_sema::Value::Allocator(_)))
    {
        return None;
    }

    if let Some(ysa_sema::Value::Float(bits)) = &expr.const_value {
        let ty = contextual_operand_type(expr, expected_ty);
        return match ty {
            Type::F32 => Some(Constant::F32((f64::from_bits(*bits) as f32).to_bits())),
            Type::F64 => Some(Constant::F64(*bits)),
            _ => None,
        };
    }

    expr.const_value.as_ref().and_then(constant_from_sema_value)
}

pub(super) fn constant_from_sema_value(value: &ysa_sema::Value) -> Option<Constant> {
    match value {
        ysa_sema::Value::Int(value) => Some(Constant::Int(*value)),
        ysa_sema::Value::Bool(value) => Some(Constant::Bool(*value)),
        ysa_sema::Value::String(value) => Some(Constant::String(value.clone())),
        ysa_sema::Value::Allocator(value) => Some(Constant::Allocator(*value)),
        ysa_sema::Value::Null(ty) => Some(Constant::Null(ty.clone())),
        ysa_sema::Value::ProcRef { canonical_path, ty } => Some(Constant::ProcRef {
            symbol: canonical_path.mangle(),
            ty: ty.clone(),
        }),
        ysa_sema::Value::Float(_) => None,
        ysa_sema::Value::Struct(_) | ysa_sema::Value::Array(_) => None,
        ysa_sema::Value::OptionNone
        | ysa_sema::Value::OptionSome(_)
        | ysa_sema::Value::Abi(_)
        | ysa_sema::Value::TargetKind(_)
        | ysa_sema::Value::TargetArch(_)
        | ysa_sema::Value::TargetOs(_)
        | ysa_sema::Value::Builtin(_)
        | ysa_sema::Value::Type(_) => None,
        ysa_sema::Value::ExternProc { .. } => None,
    }
}

pub(super) fn lower_expr_place(
    expr: &Expr,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    local_ids: &HashMap<String, LocalId>,
    locals: &[Local],
) -> Place {
    match &expr.kind {
        ExprKind::Name(name) => Place {
            local: *local_ids
                .get(name)
                .unwrap_or_else(|| panic!("TODO: MIR local `{name}` not found")),
            projections: Vec::new(),
        },
        ExprKind::Deref(base) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            place.projections.push(Projection::Deref);
            place
        }
        ExprKind::Field(base, field) => {
            let mut place = lower_expr_place(base, struct_info, local_ids, locals);
            let index = field_projection_index(&base.ty, field, struct_info);
            place.projections.push(Projection::Field(index));
            place
        }
        _ => panic!("TODO: MIR place lowering requires a place expression"),
    }
}

pub(super) fn current_field_type(
    ty: &Type,
    field: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> Type {
    match ty {
        Type::Aggregate(aggregate) => struct_info
            .get(&aggregate_key(aggregate))
            .and_then(|info| info.field_types.get(field))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "TODO: MIR field type missing for `{}.{field}`",
                    aggregate.name
                )
            }),
        Type::Slice {
            element,
            zero_terminated: _,
            gc_managed,
            allocator,
            mutable,
        } => match field {
            "len" => Type::U64,
            "ptr" => Type::UnknownArray {
                element: element.clone(),
                zero_terminated: false,
                mutable: *mutable,
                gc_managed: *gc_managed,
                allocator: *allocator,
            },
            _ => panic!("TODO: MIR slice field type missing for `{field}`"),
        },
        Type::String => match field {
            "len" => Type::U64,
            "ptr" => Type::UnknownArray {
                element: Arc::new(Type::U8),
                zero_terminated: false,
                mutable: false,
                gc_managed: false,
                allocator: None,
            },
            _ => panic!("TODO: MIR string field type missing for `{field}`"),
        },
        _ => panic!("TODO: MIR field type propagation for non-aggregate field access `{field}`"),
    }
}

pub(super) fn aggregate_key(aggregate: &AggregateType) -> (ModuleKey, DeclId) {
    (
        aggregate.module_key.clone().unwrap_or_else(|| {
            panic!(
                "TODO: MIR aggregate `{}` missing module identity",
                aggregate.name
            )
        }),
        aggregate.decl_id,
    )
}

pub(super) fn field_projection_index(
    ty: &Type,
    field: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> u32 {
    match ty {
        Type::Aggregate(aggregate) => struct_info
            .get(&aggregate_key(aggregate))
            .and_then(|info| info.field_indices.get(field))
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "TODO: MIR field index missing for `{}.{field}`",
                    aggregate.name
                )
            }),
        Type::Slice { .. } | Type::String => match field {
            "len" => 0,
            "ptr" => 1,
            _ => panic!("TODO: MIR builtin aggregate field index missing for `{field}`"),
        },
        _ => panic!("TODO: MIR field projection requires aggregate base for `{field}`"),
    }
}

pub(super) fn build_struct_lowering_info<'a>(
    modules: impl IntoIterator<Item = &'a SemanticModule>,
) -> HashMap<(ModuleKey, DeclId), StructLoweringInfo> {
    modules
        .into_iter()
        .flat_map(|module| module.decls.iter())
        .filter_map(|decl| match decl {
            Decl::Struct(item) => Some((
                (item.canonical_path.module.clone(), item.decl_id),
                StructLoweringInfo {
                    name: item.name.clone(),
                    kind: item.kind,
                    field_order: item.fields.iter().map(|field| field.name.clone()).collect(),
                    field_indices: item
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(index, field)| (field.name.clone(), index as u32))
                        .collect(),
                    field_types: item
                        .fields
                        .iter()
                        .map(|field| (field.name.clone(), field.ty.clone()))
                        .collect(),
                },
            )),
            Decl::Protocol(_) => None,
            Decl::Const(_) => None,
            Decl::Proc(_) => None,
        })
        .collect()
}

pub(super) fn proc_is_runtime_lowerable(proc: &ysa_sema::ProcDecl) -> bool {
    !proc.comptime
        && proc
            .params
            .iter()
            .all(|param| matches!(param.mode, ParamMode::Runtime))
        && is_mir_lowerable_type(&proc.return_type)
}

pub(super) fn is_compile_time_only_type(ty: &Type) -> bool {
    matches!(ty, Type::Type | Type::Module(_))
}

pub(super) fn is_mir_lowerable_type(ty: &Type) -> bool {
    match ty {
        Type::Unknown => false,
        Type::Slice { element, .. } | Type::Option(element) => is_mir_lowerable_type(element),
        Type::ErrorUnion { error, payload } => {
            is_mir_lowerable_type(error) && is_mir_lowerable_type(payload)
        }
        Type::Pointer { pointee, .. } => is_mir_lowerable_type(pointee),
        other => !is_compile_time_only_type(other),
    }
}

pub(super) fn for_stmt_is_mir_lowerable(statement: &ysa_sema::ForStmt) -> bool {
    match &statement.source {
        ForSource::Slice { value, element_ty } => {
            is_mir_lowerable_type(&value.ty)
                && is_mir_lowerable_type(element_ty)
                && statement
                    .bindings
                    .iter()
                    .all(|binding| is_mir_lowerable_type(&binding.ty))
        }
        ForSource::Range { start, end, ty, .. } => {
            is_mir_lowerable_type(&start.ty)
                && is_mir_lowerable_type(&end.ty)
                && is_mir_lowerable_type(ty)
                && statement
                    .bindings
                    .iter()
                    .all(|binding| is_mir_lowerable_type(&binding.ty))
        }
    }
}

pub(super) fn build_struct_shapes(
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> HashMap<(ModuleKey, DeclId), MirStruct> {
    struct_info
        .iter()
        .map(|(decl_id, info)| {
            let (field_names, field_types, kind) = match info.kind {
                AggregateKind::Struct => (
                    info.field_order.clone(),
                    info.field_order
                        .iter()
                        .map(|field| {
                            info.field_types.get(field).cloned().unwrap_or_else(|| {
                                panic!("TODO: MIR field type missing for `{}.{field}`", info.name)
                            })
                        })
                        .collect(),
                    MirAggregateKind::Struct,
                ),
                AggregateKind::Tag => {
                    let mut field_names = vec!["$tag".to_string()];
                    field_names.extend(info.field_order.clone());
                    let mut field_types = vec![tag_discriminant_type(info.field_order.len())];
                    field_types.extend(
                        info.field_order
                            .iter()
                            .map(|field| {
                                info.field_types.get(field).cloned().unwrap_or_else(|| {
                                    panic!(
                                        "TODO: MIR field type missing for `{}.{field}`",
                                        info.name
                                    )
                                })
                            })
                            .collect::<Vec<_>>(),
                    );
                    (field_names, field_types, MirAggregateKind::Tag)
                }
            };
            (
                decl_id.clone(),
                MirStruct {
                    name: info.name.clone(),
                    kind,
                    field_names,
                    field_types,
                },
            )
        })
        .collect()
}

pub(super) fn tag_discriminant_type(variant_count: usize) -> Type {
    if u8::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U8
    } else if u16::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U16
    } else if u32::try_from(variant_count.saturating_sub(1)).is_ok() {
        Type::U32
    } else {
        Type::U64
    }
}

pub(super) fn struct_field_order<'a>(
    struct_info: &'a HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
    aggregate: &AggregateType,
) -> &'a [String] {
    let Some(fields) = struct_info.get(&aggregate_key(aggregate)) else {
        panic!("TODO: MIR struct shape missing for `{}`", aggregate.name);
    };
    &fields.field_order
}

pub(super) fn type_is_tag(
    ty: &Type,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> bool {
    match ty {
        Type::Aggregate(aggregate) => struct_info
            .get(&aggregate_key(aggregate))
            .map(|info| matches!(info.kind, AggregateKind::Tag))
            .unwrap_or(false),
        _ => false,
    }
}

pub(super) fn type_uses_variant_match(
    ty: &Type,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> bool {
    matches!(ty, Type::ErrorUnion { .. }) || type_is_tag(ty, struct_info)
}

pub(super) fn tag_variant_index_from_type(
    ty: &Type,
    variant_name: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> u32 {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => 0,
            "ok" => 1,
            _ => panic!("TODO: MIR error union has no variant `{variant_name}`"),
        };
    }
    let Type::Aggregate(aggregate) = ty else {
        panic!("TODO: MIR tag variant index requires tag type");
    };
    struct_info
        .get(&aggregate_key(aggregate))
        .and_then(|info| info.field_indices.get(variant_name))
        .copied()
        .unwrap_or_else(|| {
            panic!(
                "TODO: MIR tag variant index missing for `{}.{}`",
                aggregate.name, variant_name
            )
        })
}

pub(super) fn tag_variant_payload_index(
    ty: &Type,
    variant_name: &str,
    struct_info: &HashMap<(ModuleKey, DeclId), StructLoweringInfo>,
) -> u32 {
    if let Type::ErrorUnion { .. } = ty {
        return match variant_name {
            "err" => 1,
            "ok" => 2,
            _ => panic!("TODO: MIR error union has no payload slot `{variant_name}`"),
        };
    }
    1 + tag_variant_index_from_type(ty, variant_name, struct_info)
}
