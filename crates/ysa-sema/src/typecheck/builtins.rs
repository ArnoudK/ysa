use super::{
    AbiKind, AggregateKind, AggregateType, AllocatorKind, Arc, CanonicalPath, ContainerId,
    DeclHead, Diagnostic, Expr, ExprAnalysisCtx, ExprKind, MemoryOrder, ResolvedKind, ResolvedName,
    Span, Type, Value, resolve_import_target, syntax, types_compatible_with_value,
};
mod alloc;
mod atomic;
mod cast;
mod ffi;
mod misc;
mod volatile;

pub(crate) use alloc::*;
pub(crate) use atomic::*;
pub(crate) use cast::*;
pub(crate) use ffi::*;
pub(crate) use misc::*;
use syntax::BuiltinKind;
pub(crate) use volatile::*;

#[expect(
    clippy::too_many_lines,
    reason = "builtin dispatch remains exhaustive in one place"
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
        ExprKind::Builtin(BuiltinKind::CreateAlloc) => {
            evaluate_create_alloc_builtin(callee.span, args, diagnostics)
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
            kind @ (BuiltinKind::IntCast | BuiltinKind::Truncate | BuiltinKind::PtrCast),
        ) => evaluate_cast_builtin(kind, callee.span, args, ctx, diagnostics),
        ExprKind::Builtin(kind @ (BuiltinKind::MemCopy | BuiltinKind::MemCopyN)) => {
            evaluate_mem_copy_builtin(kind, callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::MemSet) => {
            evaluate_mem_set_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorCreate) => {
            evaluate_allocator_create(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorAlloc) => {
            evaluate_allocator_alloc(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::GcSpawn) => {
            super::gc_threads::evaluate_gc_spawn(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::GcJoin) => {
            super::gc_threads::evaluate_gc_join(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorRealloc) => {
            evaluate_allocator_realloc(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorFree) => {
            evaluate_allocator_free(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::Extern
            | BuiltinKind::CallbackBorrowed
            | BuiltinKind::CallbackRetained),
        ) => evaluate_ffi_builtin(kind, callee.span, args, diagnostics),
        ExprKind::Builtin(BuiltinKind::Closure) => {
            evaluate_closure_builtin(callee.span, args, diagnostics)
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
        ExprKind::Builtin(BuiltinKind::GlobalAsm) => reject_global_asm(callee.span, diagnostics),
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

fn evaluate_create_alloc_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 1 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@createAlloc",
            "1 argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Allocator(allocator)) = args[0].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@createAlloc",
            "an allocator policy",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    if matches!(allocator, AllocatorKind::Gc) {
        diagnostics.push(Diagnostic::create_alloc_cannot_create_gc_allocator(Some(
            args[0].span,
        )));
        return (Type::Unknown, None, None);
    }
    (Type::Allocator, Some(Value::Allocator(*allocator)), None)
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

pub(crate) fn builtin_allocator_argument<'a>(
    builtin_name: &str,
    builtin_span: Span,
    args: &'a [Expr],
    explicit_len: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<&'a Expr> {
    if args.len() != explicit_len {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            builtin_name,
            format!("{explicit_len} arguments"),
            Some(builtin_span),
        ));
        return None;
    }
    let allocator_value = &args[0];
    if allocator_value.ty != Type::Allocator {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            builtin_name,
            "an `Allocator` as its first argument",
            Some(allocator_value.span),
        ));
        return None;
    }
    Some(allocator_value)
}

pub(crate) fn builtin_method_name_for_receiver(
    ty: &Type,
    name: &str,
) -> Option<syntax::BuiltinKind> {
    match (ty, name) {
        (Type::Allocator, "create") => Some(syntax::BuiltinKind::AllocatorCreate),
        (Type::Allocator, "alloc") => Some(syntax::BuiltinKind::AllocatorAlloc),
        (Type::Allocator, "realloc") => Some(syntax::BuiltinKind::AllocatorRealloc),
        (Type::Allocator, "free") => Some(syntax::BuiltinKind::AllocatorFree),
        _ => None,
    }
}

fn allocator_kind_from_value(expr: &Expr) -> Option<AllocatorKind> {
    match expr.const_value.as_ref() {
        Some(Value::Allocator(allocator)) => Some(*allocator),
        _ => None,
    }
}

pub(crate) fn allocator_kind_for_member(name: &str) -> Option<AllocatorKind> {
    match name {
        "c_alloc" => Some(AllocatorKind::C),
        "arena_alloc" => Some(AllocatorKind::Arena),
        "stack" => Some(AllocatorKind::Stack),
        _ => None,
    }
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

pub(crate) fn gc_allocatable_type(ty: &Type) -> bool {
    !super::types::is_compile_time_only_type(ty) && !matches!(ty, Type::Unknown)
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
        gc_managed,
        allocator,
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
            gc_managed: *gc_managed,
            allocator: *allocator,
        },
        None,
        None,
    )
}
