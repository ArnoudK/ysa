use std::collections::HashSet;

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::{BuiltinKind, ExprSyntax, ItemSyntax, ModuleSyntax};

use crate::{AbiKind, DeclHead, DeclId, ExportDecl, GlobalAsmLine, ParamMode};

/// Resolves explicit `@export(.c, "symbol", procedure)` directives by declaration identity.
#[must_use]
pub fn collect_export_decls(
    module: &ModuleSyntax,
    heads: &[DeclHead],
) -> (Vec<ExportDecl>, Vec<Diagnostic>) {
    let mut exports = Vec::new();
    let mut diagnostics = Vec::new();
    let mut symbols = HashSet::new();
    let mut procedures = HashSet::<DeclId>::new();
    for item in &module.items {
        let ItemSyntax::Directive(directive) = item else {
            continue;
        };
        let ExprSyntax::Call(callee, args) = &directive.expr else {
            continue;
        };
        let ExprSyntax::Builtin(builtin) = callee.as_ref() else {
            continue;
        };
        if !matches!(builtin.kind, BuiltinKind::Export) {
            continue;
        }
        match collect_export_decl(args, builtin.span, heads, &mut symbols, &mut procedures) {
            Ok(export) => exports.push(export),
            Err(diagnostic) => diagnostics.push(*diagnostic),
        }
    }
    (exports, diagnostics)
}

fn collect_export_decl(
    args: &[ExprSyntax],
    builtin_span: Span,
    heads: &[DeclHead],
    symbols: &mut HashSet<String>,
    procedures: &mut HashSet<DeclId>,
) -> Result<ExportDecl, Box<Diagnostic>> {
    if args.len() != 3 {
        return Err(Box::new(Diagnostic::invalid_export(
            "@export requires `.c`, a native symbol string, and a local procedure name",
            Some(builtin_span),
        )));
    }
    if !matches!(&args[0], ExprSyntax::InferredMember(member) if member.name == "c") {
        return Err(Box::new(Diagnostic::invalid_export(
            "@export currently requires the `.c` ABI",
            Some(expr_span(&args[0])),
        )));
    }
    let ExprSyntax::String(symbol, symbol_span) = &args[1] else {
        return Err(Box::new(Diagnostic::invalid_export(
            "@export requires a string literal native symbol",
            Some(expr_span(&args[1])),
        )));
    };
    if !valid_c_symbol(symbol) {
        return Err(Box::new(Diagnostic::invalid_export(
            format!("invalid C export symbol `{symbol}`"),
            Some(*symbol_span),
        )));
    }
    let ExprSyntax::Name(reference) = &args[2] else {
        return Err(Box::new(Diagnostic::invalid_export(
            "@export requires an unqualified local procedure name",
            Some(expr_span(&args[2])),
        )));
    };
    let proc = heads
        .iter()
        .find_map(|head| match head {
            DeclHead::Proc(proc) if proc.name.as_ref() == reference.name => Some(proc.as_ref()),
            _ => None,
        })
        .ok_or_else(|| {
            Box::new(Diagnostic::invalid_export(
                format!("`{}` is not a local procedure declaration", reference.name),
                Some(reference.span),
            ))
        })?;
    if proc.comptime
        || proc
            .params
            .iter()
            .any(|param| param.mode != ParamMode::Runtime)
    {
        return Err(Box::new(Diagnostic::invalid_export(
            format!(
                "procedure `{}` does not have a fully runtime C ABI",
                proc.name
            ),
            Some(reference.span),
        )));
    }
    if proc.name.as_ref() == "main" {
        return Err(Box::new(Diagnostic::invalid_export(
            "the YSA entry procedure `main` cannot also declare a native export",
            Some(reference.span),
        )));
    }
    if !symbols.insert(symbol.clone()) {
        return Err(Box::new(Diagnostic::invalid_export(
            format!("native export symbol `{symbol}` is declared more than once"),
            Some(*symbol_span),
        )));
    }
    if !procedures.insert(proc.decl_id) {
        return Err(Box::new(Diagnostic::invalid_export(
            format!("procedure `{}` is exported more than once", proc.name),
            Some(reference.span),
        )));
    }
    Ok(ExportDecl {
        abi: AbiKind::C,
        symbol: symbol.clone(),
        decl_id: proc.decl_id,
        canonical_path: proc.canonical_path.clone(),
        reference_span: reference.span,
        span: Span::new(builtin_span.start, reference.span.end),
    })
}

fn valid_c_symbol(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

fn expr_span(expr: &ExprSyntax) -> Span {
    match expr {
        ExprSyntax::Int(_, span)
        | ExprSyntax::Float(_, span)
        | ExprSyntax::Bool(_, span)
        | ExprSyntax::String(_, span)
        | ExprSyntax::ArrayValue(_, span)
        | ExprSyntax::StructType(_, span)
        | ExprSyntax::StructValue(_, _, span)
        | ExprSyntax::FlagsValue(_, _, span)
        | ExprSyntax::AddressOf(_, span)
        | ExprSyntax::Deref(_, span)
        | ExprSyntax::Index(_, _, span)
        | ExprSyntax::TagValue(_, _, span)
        | ExprSyntax::Not(_, span)
        | ExprSyntax::Try(_, span)
        | ExprSyntax::OrElse(_, _, span)
        | ExprSyntax::Neg(_, span)
        | ExprSyntax::Binary(_, _, _, span)
        | ExprSyntax::SliceRange { span, .. }
        | ExprSyntax::Catch { span, .. } => *span,
        ExprSyntax::Type(ty) => crate::typecheck::syntax_type_span(ty),
        ExprSyntax::Name(name) | ExprSyntax::InferredMember(name) => name.span,
        ExprSyntax::Builtin(builtin) => builtin.span,
        ExprSyntax::Field(_, field) => field.span,
        ExprSyntax::Call(callee, _) => expr_span(callee),
    }
}

/// Collects `@globalAsm([...])` module-level assembly lines.
#[must_use]
pub fn collect_global_asm(module: &ModuleSyntax) -> (Vec<GlobalAsmLine>, Vec<Diagnostic>) {
    let mut lines = Vec::new();
    let mut diagnostics = Vec::new();
    for item in &module.items {
        let ItemSyntax::Directive(directive) = item else {
            continue;
        };
        let ExprSyntax::Call(callee, args) = &directive.expr else {
            continue;
        };
        let ExprSyntax::Builtin(builtin) = callee.as_ref() else {
            continue;
        };
        if !matches!(builtin.kind, BuiltinKind::GlobalAsm) {
            continue;
        }
        if args.len() != 1 {
            diagnostics.push(Diagnostic::invalid_builtin_use(
                "@globalAsm",
                "expects one array of assembly-line strings",
                Some(builtin.span),
            ));
            continue;
        }
        let ExprSyntax::ArrayValue(elements, _) = &args[0] else {
            diagnostics.push(Diagnostic::invalid_builtin_use(
                "@globalAsm",
                "expects an array of assembly-line strings",
                Some(expr_span(&args[0])),
            ));
            continue;
        };
        for element in elements {
            let ExprSyntax::String(text, span) = element else {
                diagnostics.push(Diagnostic::invalid_builtin_use(
                    "@globalAsm",
                    "assembly lines must be string literals",
                    Some(expr_span(element)),
                ));
                continue;
            };
            lines.push(GlobalAsmLine {
                text: text.clone(),
                span: *span,
            });
        }
    }
    (lines, diagnostics)
}
