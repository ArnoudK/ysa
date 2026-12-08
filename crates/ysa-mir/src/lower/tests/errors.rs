use super::Required;
use super::RequiredError;
use crate::{Rvalue, Statement, lower_to_mir};
use std::sync::Arc;
use ysa_diagnostics::Span;
use ysa_sema::{Decl, ExprKind, Stmt, analyze};
use ysa_syntax::parse;

#[test]
fn lower_to_mir_reports_missing_return_with_source_location() {
    let source = "main :: proc() i32 {}";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let error = lower_to_mir(&analysis.module).required_error();

    assert_eq!(error.source_path.as_deref(), Some("<memory>"));
    assert_eq!(error.span, Some(Span::new(0, 4)));
    assert!(
        error
            .function
            .as_deref()
            .is_some_and(|name| name.ends_with("main"))
    );
    assert!(error.message.contains("without returning a value"));
}

#[test]
fn lower_to_mir_reports_malformed_option_expression_without_panicking() {
    let parsed = parse("main :: proc() i32 { return 1 }");
    let mut module = analyze(&parsed.module).module;
    let Some(return_expr) = module.decls.iter_mut().find_map(|decl| {
        let Decl::Proc(proc) = decl else {
            return None;
        };
        Arc::make_mut(proc)
            .body
            .statements
            .iter_mut()
            .find_map(|statement| {
                let Stmt::Return {
                    value: Some(value), ..
                } = statement
                else {
                    return None;
                };
                Some(value)
            })
    }) else {
        panic!("test semantic module must contain a return expression");
    };
    let inner = return_expr.clone();
    return_expr.kind = ExprKind::OptionSome(Box::new(inner));
    return_expr.const_value = None;
    let span = return_expr.span;

    let error = lower_to_mir(&module).required_error();
    assert_eq!(error.source_path.as_deref(), Some("<memory>"));
    assert_eq!(error.span, Some(span));
    assert!(error.message.contains("non-option type `i32`"));
}

#[test]
fn lower_to_mir_reports_unregistered_local_without_panicking() {
    let parsed = parse("main :: proc() i32 { return 1 }");
    let mut module = analyze(&parsed.module).module;
    let Some(return_expr) = module.decls.iter_mut().find_map(|decl| {
        let Decl::Proc(proc) = decl else {
            return None;
        };
        Arc::make_mut(proc)
            .body
            .statements
            .iter_mut()
            .find_map(|statement| {
                let Stmt::Return {
                    value: Some(value), ..
                } = statement
                else {
                    return None;
                };
                Some(value)
            })
    }) else {
        panic!("test semantic module must contain a return expression");
    };
    return_expr.kind = ExprKind::Name("missing".to_string());
    return_expr.const_value = None;
    return_expr.resolved_to = None;
    let span = return_expr.span;

    let error = lower_to_mir(&module).required_error();
    assert_eq!(error.source_path.as_deref(), Some("<memory>"));
    assert_eq!(error.span, Some(span));
    assert!(error.message.contains("local `missing` was not registered"));
}

#[test]
fn lower_to_mir_preserves_source_path_and_binary_span() {
    let source = "main :: proc() i32 {\n    value := 1 + 2\n    return value\n}\n";
    let parsed = parse(source);
    let analysis = analyze(&parsed.module);
    let mir = lower_to_mir(&analysis.module).required();

    assert_eq!(mir.source_path.as_deref(), Some("<memory>"));
    let statement = &mir.functions[0].blocks[0].statements[0];
    let Statement::Assign { value, .. } = statement else {
        panic!("expected assign");
    };
    let Rvalue::Binary { source, .. } = value else {
        panic!("expected binary");
    };
    assert_ne!(source.span, Span::new(0, 0));

    let Some(statement) = analysis.module.decls.iter().find_map(|decl| {
        if let ysa_sema::Decl::Proc(proc) = decl {
            proc.body.statements.first()
        } else {
            None
        }
    }) else {
        panic!("expected procedure statement");
    };
    let Stmt::Bind { value: expr, .. } = statement else {
        panic!("expected bind");
    };
    assert_eq!(source.span, expr.span);
}

#[test]
fn rejects_unknown_runtime_values_instead_of_erasing_statements() {
    let parsed = parse("main :: proc() i32 {\n    value := 1\n    return value\n}");
    let module = analyze(&parsed.module).module;
    for nested in [false, true] {
        let mut module = module.clone();
        let Some(Decl::Proc(proc)) = module
            .decls
            .iter_mut()
            .find(|decl| matches!(decl, Decl::Proc(_)))
        else {
            panic!("missing proc");
        };
        let Stmt::Bind { binding, value, .. } = &mut Arc::make_mut(proc).body.statements[0] else {
            panic!("missing binding");
        };
        binding.ty = if nested {
            ysa_sema::Type::FixedArray {
                element: Arc::new(ysa_sema::Type::Unknown),
                len: 1,
            }
        } else {
            ysa_sema::Type::Unknown
        };
        value.ty = binding.ty.clone();
        let error = lower_to_mir(&module).required_error();
        assert!(error.message.contains("cannot be lowered"), "{error}");
        assert!(error.span.is_some());
    }
}

#[test]
fn reports_missing_give_target_in_the_imported_procedure_file() {
    let parsed = parse("main :: proc() i32 { return 1 }");
    let mut module = analyze(&parsed.module).module;
    let Some(Decl::Proc(proc)) = module
        .decls
        .iter_mut()
        .find(|decl| matches!(decl, Decl::Proc(_)))
    else {
        panic!("missing proc");
    };
    let proc = Arc::make_mut(proc);
    proc.canonical_path.module = ysa_sema::ModuleKey::SourcePath("imported.ysa".into());
    let Stmt::Return {
        value: Some(value), ..
    } = proc.body.statements.remove(0)
    else {
        panic!("missing return");
    };
    proc.body.statements.push(Stmt::Give {
        span: value.span,
        value: Some(value),
    });
    let error = lower_to_mir(&module).required_error();
    assert_eq!(error.source_path.as_deref(), Some("imported.ysa"));
    assert!(error.message.contains("give has no enclosing"));
    assert!(error.span.is_some());
}
