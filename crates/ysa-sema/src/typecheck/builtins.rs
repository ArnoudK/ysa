use super::{
    AbiKind, AggregateKind, AggregateType, Arc, CanonicalPath, ContainerId, DeclHead, Diagnostic,
    Expr, ExprAnalysisCtx, ExprKind, MemoryOrder, ResolvedKind, ResolvedName, Span, Type, Value,
    resolve_import_target, syntax, types_compatible_with_value,
};
mod atomic;
mod cast;
mod ffi;
mod memory;
mod misc;
mod volatile;

pub(crate) use atomic::*;
pub(crate) use cast::*;
pub(crate) use ffi::*;
pub(crate) use memory::*;
pub(crate) use misc::*;
use syntax::BuiltinKind;
pub(crate) use volatile::*;

#[expect(
    clippy::too_many_lines,
    reason = "one dispatch arm per builtin keeps every builtin visibly handled"
)]
pub(crate) fn evaluate_builtin_call(
    callee: &Expr,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match &callee.kind {
        ExprKind::Builtin(BuiltinKind::WithGc) => {
            evaluate_no_arg_builtin("@withGC", Type::Unit, callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::CreateGc) => {
            let gc_type = ctx
                .module_registry
                .get_by_module_key(&crate::ModuleKey::SourcePath(
                    crate::builtin_module_path().into(),
                ))
                .and_then(|module| module.structs.aggregate_type("Gc"))
                .map(Type::Aggregate);
            let Some(gc_type) = gc_type else {
                diagnostics.push(Diagnostic::compile_error(
                    "built-in GC struct is unavailable",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            };
            evaluate_no_arg_builtin("@createGC", gc_type, callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::SliceFromPtr) => {
            evaluate_slice_from_ptr_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::Null) => {
            evaluate_null_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::CompileError) => {
            evaluate_compile_error_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::Assert) => {
            evaluate_assert_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::IntCast
            | BuiltinKind::Truncate
            | BuiltinKind::PtrCast
            | BuiltinKind::FloatFromInt
            | BuiltinKind::IntFromFloat
            | BuiltinKind::FloatCast),
        ) => evaluate_cast_builtin(kind, callee.span, args, ctx, diagnostics),
        ExprKind::Builtin(kind @ (BuiltinKind::MemCopy | BuiltinKind::MemCopyN)) => {
            evaluate_mem_copy_builtin(kind, callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::MemSet) => {
            evaluate_mem_set_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::Splat) => {
            evaluate_splat_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::GcSpawn) => {
            super::gc_threads::evaluate_gc_spawn(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::GcJoin) => {
            super::gc_threads::evaluate_gc_join(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::Extern
            | BuiltinKind::CallbackBorrowed
            | BuiltinKind::CallbackRetained),
        ) => evaluate_ffi_builtin(kind, callee.span, args, diagnostics),
        ExprKind::Builtin(BuiltinKind::Closure) => {
            evaluate_closure_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::TagRepr) => {
            evaluate_tag_repr_builtin(callee.span, args, ctx, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::OffsetOf) => {
            evaluate_offset_of_builtin(callee.span, args, ctx, diagnostics)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::SizeOf | BuiltinKind::AlignOf | BuiltinKind::TypeTrace),
        ) => evaluate_layout_builtin(kind, callee.span, args, ctx, diagnostics),
        ExprKind::Builtin(
            kind @ (BuiltinKind::SystemLibrary
            | BuiltinKind::JsModule
            | BuiltinKind::ObjectFile
            | BuiltinKind::LibraryFile),
        ) => evaluate_link_builtin(&format!("@{}", kind.name()), callee.span, args, diagnostics),
        ExprKind::Builtin(BuiltinKind::LinkSet) => evaluate_link_set_builtin(args, diagnostics),
        ExprKind::Builtin(BuiltinKind::This) => {
            evaluate_this_builtin(callee.span, args, ctx, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::Import) => {
            evaluate_import_builtin(callee.span, args, ctx, diagnostics)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::GlobalAsm
            | BuiltinKind::Export
            | BuiltinKind::Link
            | BuiltinKind::Asm
            | BuiltinKind::Atomic
            | BuiltinKind::Conforms),
        ) => reject_builtin_in_expression(kind, callee.span, diagnostics),
        ExprKind::Builtin(BuiltinKind::InternalTypeExpr | BuiltinKind::InternalTypeArg) => {
            diagnostics.push(Diagnostic::not_callable("type", Some(callee.span)));
            (Type::Unknown, None, None)
        }
        ExprKind::Builtin(BuiltinKind::Protocol) => {
            unreachable!("protocol objects are built before builtin calls are evaluated")
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::AtomicInit
            | BuiltinKind::AtomicLoad
            | BuiltinKind::AtomicStore
            | BuiltinKind::AtomicExchange
            | BuiltinKind::AtomicCompareExchange
            | BuiltinKind::AtomicFetchAdd
            | BuiltinKind::AtomicFetchSub
            | BuiltinKind::AtomicFetchAnd
            | BuiltinKind::AtomicFetchOr
            | BuiltinKind::AtomicFetchXor),
        ) => evaluate_atomic_builtin(kind, callee.span, args, diagnostics),
        ExprKind::Builtin(kind @ (BuiltinKind::VolatileLoad | BuiltinKind::VolatileStore)) => {
            evaluate_volatile_builtin(kind, callee.span, args, diagnostics)
        }
        // The callee is not a builtin; the caller resolves it as a proc call.
        _ => (Type::Unknown, None, None),
    }
}

fn evaluate_no_arg_builtin(
    name: &str,
    result: Type,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !args.is_empty() {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            name,
            "no arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    (result, None, None)
}

fn evaluate_null_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 1 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@null",
            "1 type argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(target_ty @ (Type::Pointer { .. } | Type::UnknownArray { .. }))) =
        args[0].const_value.as_ref()
    else {
        let actual = args[0].const_value.as_ref().and_then(|value| match value {
            Value::Type(ty) => Some(ty.display()),
            _ => None,
        });
        if let Some(actual) = actual {
            diagnostics.push(Diagnostic::null_requires_pointer_type(
                actual,
                Some(args[0].span),
            ));
        } else {
            diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                "@null",
                "a pointer type",
                Some(args[0].span),
            ));
        }
        return (Type::Unknown, None, None);
    };
    (
        target_ty.clone(),
        Some(Value::Null(target_ty.clone())),
        None,
    )
}

fn evaluate_compile_error_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 1 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@compileError",
            "one string argument",
            Some(callee_span),
        ));
    } else if args[0].ty != Type::String {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@compileError",
            "a string argument",
            Some(args[0].span),
        ));
    }
    (Type::Unknown, None, None)
}

pub(crate) fn abi_kind_for_member(name: &str) -> Option<AbiKind> {
    match name {
        "c" => Some(AbiKind::C),
        _ => None,
    }
}

pub(crate) fn extern_proc_type(callee: &Expr) -> Option<&Type> {
    match callee.const_value.as_ref() {
        Some(Value::ExternProc { ty, .. }) => Some(ty),
        _ => None,
    }
}

pub(crate) fn proc_value_type(callee: &Expr) -> Option<&Type> {
    match &callee.ty {
        Type::Proc { .. } => Some(&callee.ty),
        _ => extern_proc_type(callee),
    }
}

pub(crate) fn integer_argument_valid(expr: &Expr) -> bool {
    super::types::is_integer_like(&expr.ty) || expr.ty == Type::Unknown
}

fn evaluate_slice_from_ptr_builtin(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@sliceFromPtr",
            "2 arguments",
            Some(span),
        ));
        return (Type::Unknown, None, None);
    }
    let Type::UnknownArray {
        element,
        zero_terminated: false,
        mutable,
    } = &args[0].ty
    else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@sliceFromPtr",
            "a non-terminated [*] pointer as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    if !matches!(args[1].ty, Type::U64 | Type::ConstInt)
        || matches!(args[1].const_value, Some(Value::Int(value)) if value < 0)
    {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@sliceFromPtr",
            "a non-negative u64 length as its second argument",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    }
    (
        Type::Slice {
            element: Arc::clone(element),
            zero_terminated: false,
            mutable: *mutable,
        },
        None,
        None,
    )
}
