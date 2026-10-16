use std::collections::HashSet;

use ysa_diagnostics::{Diagnostic, Span};
use ysa_syntax::{BuiltinKind, ExprSyntax, ItemSyntax, ModuleSyntax};

use crate::{
    AbiKind, DeclHead, DeclId, ExportAlias, ExportDecl, GlobalAsmLine, ParamMode, RecursionContract,
};

#[derive(Default)]
struct ExportOptions {
    aliases: Vec<ExportAlias>,
    weak: bool,
    hidden: bool,
    section: Option<String>,
}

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
        let ExprSyntax::Call(callee, args, _) = &directive.expr else {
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
    if !matches!(args.len(), 3 | 4) {
        return Err(Box::new(Diagnostic::invalid_export(
            "@export requires `.c`, a native symbol string, a local procedure name, and an optional symbol-control array",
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
    let options = if let Some(options) = args.get(3) {
        collect_export_options(options)?
    } else {
        ExportOptions::default()
    };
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
    validate_export_symbols(symbol, *symbol_span, &options.aliases, symbols)?;
    if !procedures.insert(proc.decl_id) {
        return Err(Box::new(Diagnostic::invalid_export(
            format!("procedure `{}` is exported more than once", proc.name),
            Some(reference.span),
        )));
    }
    symbols.insert(symbol.clone());
    symbols.extend(options.aliases.iter().map(|alias| alias.symbol.clone()));
    Ok(ExportDecl {
        abi: AbiKind::C,
        symbol: symbol.clone(),
        aliases: options.aliases,
        weak: options.weak,
        hidden: options.hidden,
        section: options.section,
        decl_id: proc.decl_id,
        canonical_path: proc.canonical_path.clone(),
        reference_span: reference.span,
        span: Span::new(builtin_span.start, reference.span.end),
    })
}

fn validate_export_symbols(
    symbol: &str,
    symbol_span: Span,
    aliases: &[ExportAlias],
    symbols: &HashSet<String>,
) -> Result<(), Box<Diagnostic>> {
    if symbols.contains(symbol) {
        return Err(Box::new(Diagnostic::invalid_export(
            format!("native export symbol `{symbol}` is declared more than once"),
            Some(symbol_span),
        )));
    }
    for alias in aliases {
        if alias.symbol == symbol || symbols.contains(&alias.symbol) {
            return Err(Box::new(Diagnostic::invalid_export(
                format!(
                    "native export symbol `{}` is declared more than once",
                    alias.symbol
                ),
                Some(alias.span),
            )));
        }
    }
    Ok(())
}

fn collect_export_options(expr: &ExprSyntax) -> Result<ExportOptions, Box<Diagnostic>> {
    let ExprSyntax::ArrayValue(items, _) = expr else {
        return Err(Box::new(Diagnostic::invalid_export(
            "@export symbol controls must be an array",
            Some(expr_span(expr)),
        )));
    };
    let mut options = ExportOptions::default();
    let mut alias_symbols = HashSet::new();
    for item in items {
        match item {
            ExprSyntax::InferredMember(member) if member.name == "weak" => {
                if options.weak {
                    return Err(Box::new(Diagnostic::invalid_export(
                        "duplicate `.weak` export control",
                        Some(member.span),
                    )));
                }
                options.weak = true;
            }
            ExprSyntax::InferredMember(member) if member.name == "hidden" => {
                if options.hidden {
                    return Err(Box::new(Diagnostic::invalid_export(
                        "duplicate `.hidden` export control",
                        Some(member.span),
                    )));
                }
                options.hidden = true;
            }
            ExprSyntax::Call(callee, args, _) => {
                let ExprSyntax::InferredMember(control) = callee.as_ref() else {
                    return Err(Box::new(invalid_export_control(item)));
                };
                if args.len() != 1 {
                    return Err(Box::new(Diagnostic::invalid_export(
                        format!(
                            "`.{}` export control expects one string literal",
                            control.name
                        ),
                        Some(control.span),
                    )));
                }
                let ExprSyntax::String(value, span) = &args[0] else {
                    return Err(Box::new(Diagnostic::invalid_export(
                        format!(
                            "`.{}` export control expects one string literal",
                            control.name
                        ),
                        Some(expr_span(&args[0])),
                    )));
                };
                match control.name.as_ref() {
                    "section" => {
                        if value.is_empty() || value.contains('\0') {
                            return Err(Box::new(Diagnostic::invalid_export(
                                "export section must be a non-empty string without null bytes",
                                Some(*span),
                            )));
                        }
                        if options.section.replace(value.clone()).is_some() {
                            return Err(Box::new(Diagnostic::invalid_export(
                                "duplicate `.section` export control",
                                Some(control.span),
                            )));
                        }
                    }
                    "alias" => {
                        if !valid_c_symbol(value) {
                            return Err(Box::new(Diagnostic::invalid_export(
                                format!("invalid C export alias `{value}`"),
                                Some(*span),
                            )));
                        }
                        if !alias_symbols.insert(value.clone()) {
                            return Err(Box::new(Diagnostic::invalid_export(
                                format!("native export alias `{value}` is declared more than once"),
                                Some(*span),
                            )));
                        }
                        options.aliases.push(ExportAlias {
                            symbol: value.clone(),
                            span: *span,
                        });
                    }
                    _ => return Err(Box::new(invalid_export_control(item))),
                }
            }
            _ => return Err(Box::new(invalid_export_control(item))),
        }
    }
    Ok(options)
}

fn invalid_export_control(expr: &ExprSyntax) -> Diagnostic {
    Diagnostic::invalid_export(
        "export controls are `.weak`, `.hidden`, `.section(\"name\")`, or `.alias(\"symbol\")`",
        Some(expr_span(expr)),
    )
}

fn valid_c_symbol(symbol: &str) -> bool {
    let mut chars = symbol.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|character| character == '_' || character.is_ascii_alphanumeric())
}

use ysa_syntax::syntax_expr_span as expr_span;

/// Collects `@globalAsm([...])` module-level assembly lines.
#[must_use]
pub fn collect_global_asm(module: &ModuleSyntax) -> (Vec<GlobalAsmLine>, Vec<Diagnostic>) {
    let mut lines = Vec::new();
    let mut diagnostics = Vec::new();
    for item in &module.items {
        let ItemSyntax::Directive(directive) = item else {
            continue;
        };
        let ExprSyntax::Call(callee, args, _) = &directive.expr else {
            continue;
        };
        let ExprSyntax::Builtin(builtin) = callee.as_ref() else {
            continue;
        };
        if !matches!(builtin.kind, BuiltinKind::GlobalAsm) {
            continue;
        }
        if args.is_empty() || args.len() > 2 {
            diagnostics.push(Diagnostic::invalid_builtin_use(
                "@globalAsm",
                "expects an array of assembly-line strings plus an optional option array",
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
        let mut contract = RecursionContract::Unknown;
        if let Some(options) = args.get(1)
            && !collect_global_asm_options(options, &mut contract, &mut diagnostics)
        {
            continue;
        }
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
                contract,
            });
        }
    }
    (lines, diagnostics)
}

/// Reads the optional `@globalAsm` option array and reports whether it is valid.
fn collect_global_asm_options(
    options: &ExprSyntax,
    contract: &mut RecursionContract,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    let expected = "an option array of `.non_recursive`";
    let ExprSyntax::ArrayValue(elements, _) = options else {
        diagnostics.push(Diagnostic::invalid_builtin_use(
            "@globalAsm",
            expected,
            Some(expr_span(options)),
        ));
        return false;
    };
    for element in elements {
        let name = match element {
            ExprSyntax::InferredMember(name) | ExprSyntax::Name(name) => name.name.as_str(),
            _ => {
                diagnostics.push(Diagnostic::invalid_builtin_use(
                    "@globalAsm",
                    expected,
                    Some(expr_span(element)),
                ));
                return false;
            }
        };
        if name != "non_recursive" {
            diagnostics.push(Diagnostic::invalid_builtin_use(
                "@globalAsm",
                format!("unknown option `.{name}`; expected {expected}"),
                Some(expr_span(element)),
            ));
            return false;
        }
        if contract.trusted() {
            diagnostics.push(Diagnostic::invalid_builtin_use(
                "@globalAsm",
                format!("duplicate `.{name}` option"),
                Some(expr_span(element)),
            ));
            return false;
        }
        *contract = RecursionContract::NonRecursive;
    }
    true
}
